use once_cell::sync::Lazy;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

macro_rules! counter {
    ($name:ident) => {
        static $name: AtomicU64 = AtomicU64::new(0);
    };
}
counter!(DB_OPEN_RW);
counter!(DB_OPEN_RO);
counter!(DB_PHYSICAL_RW);
counter!(DB_PHYSICAL_RO);
counter!(DB_POOL_HIT_RW);
counter!(DB_POOL_HIT_RO);
counter!(DB_TXN_COMMIT);
counter!(DB_GROUP_COMMITS);
counter!(DB_GROUP_COMMIT_ITEMS);
counter!(DB_TXN_ROLLBACK);
counter!(DB_BUSY);
counter!(DB_SLOW);
counter!(CONTENT_HASH_HIT);
counter!(CONTENT_HASH_MISS);
counter!(CONTENT_HASH_BYTES);
counter!(CATALOG_DIRECTORY_SCANS);
counter!(CATALOG_SCOPE_SCANS);
counter!(CATALOG_ENTRIES);
counter!(CATALOG_STALE_SERVED);
counter!(X_ACCEL_RESPONSES);
counter!(APP_STREAM_RESPONSES);
counter!(APP_STREAM_BYTES);
counter!(SHARE_STREAM_RESPONSES);
counter!(UPLOAD_DATA_SYNCS);
counter!(UPLOAD_DIR_SYNCS);
counter!(CORE_EVENTS);
counter!(QUOTA_USAGE_SCANS);
counter!(QUOTA_USAGE_REUSED);
counter!(QUOTA_FAST_ADMITS);
counter!(ANTIVIRUS_SCANS);
counter!(ANTIVIRUS_INFECTED);
counter!(APP_INSTALLS);
counter!(JOB_ENQUEUED);
counter!(JOB_CLAIMED);
counter!(JOB_RECOVERED);
counter!(JOB_SUCCEEDED);
counter!(JOB_RETRIED);
counter!(JOB_DEAD);
counter!(PROCESS_SPAWNS);
counter!(BUFFER_LEASES);
counter!(BUFFER_GROWS);
counter!(BUFFER_ZEROED_BYTES);
counter!(ROUTE_SAMPLES_DROPPED);

fn inc(counter: &AtomicU64, value: u64) {
    counter.fetch_add(value, Ordering::Relaxed);
}
pub fn db_open_rw() {
    inc(&DB_OPEN_RW, 1)
}
pub fn db_open_ro() {
    inc(&DB_OPEN_RO, 1)
}
pub fn db_physical(rw: bool) {
    inc(if rw { &DB_PHYSICAL_RW } else { &DB_PHYSICAL_RO }, 1)
}
pub fn db_pool_hit(rw: bool) {
    inc(if rw { &DB_POOL_HIT_RW } else { &DB_POOL_HIT_RO }, 1)
}
pub fn db_group_commit(items: u64) {
    inc(&DB_GROUP_COMMITS, 1);
    inc(&DB_GROUP_COMMIT_ITEMS, items)
}
pub fn db_txn(committed: bool) {
    inc(if committed { &DB_TXN_COMMIT } else { &DB_TXN_ROLLBACK }, 1)
}
pub fn db_busy() {
    inc(&DB_BUSY, 1)
}
pub fn db_slow() {
    inc(&DB_SLOW, 1)
}
pub fn hash_hit() {
    inc(&CONTENT_HASH_HIT, 1)
}
pub fn hash_miss(bytes: u64) {
    inc(&CONTENT_HASH_MISS, 1);
    inc(&CONTENT_HASH_BYTES, bytes)
}
pub fn catalog_directory_scan(entries: usize) {
    inc(&CATALOG_DIRECTORY_SCANS, 1);
    inc(&CATALOG_ENTRIES, entries as u64)
}
pub fn catalog_scope_scan(entries: usize) {
    inc(&CATALOG_SCOPE_SCANS, 1);
    inc(&CATALOG_ENTRIES, entries as u64)
}
pub fn catalog_stale_served() {
    inc(&CATALOG_STALE_SERVED, 1)
}
pub fn x_accel() {
    inc(&X_ACCEL_RESPONSES, 1)
}
pub fn app_stream_response() {
    inc(&APP_STREAM_RESPONSES, 1)
}
pub fn app_stream_bytes(bytes: u64) {
    inc(&APP_STREAM_BYTES, bytes)
}
pub fn share_stream() {
    inc(&SHARE_STREAM_RESPONSES, 1)
}
pub fn upload_data_sync() {
    inc(&UPLOAD_DATA_SYNCS, 1)
}
pub fn upload_dir_sync() {
    inc(&UPLOAD_DIR_SYNCS, 1)
}
pub fn core_event() {
    inc(&CORE_EVENTS, 1)
}
pub fn quota_usage_scanned() {
    inc(&QUOTA_USAGE_SCANS, 1)
}
pub fn quota_usage_reused() {
    inc(&QUOTA_USAGE_REUSED, 1)
}
pub fn quota_fast_admit() {
    inc(&QUOTA_FAST_ADMITS, 1)
}
pub fn antivirus_scanned() {
    inc(&ANTIVIRUS_SCANS, 1)
}
pub fn antivirus_infected() {
    inc(&ANTIVIRUS_INFECTED, 1)
}
pub fn app_installed() {
    inc(&APP_INSTALLS, 1)
}
pub fn job_enqueued() {
    inc(&JOB_ENQUEUED, 1)
}
pub fn job_claimed() {
    inc(&JOB_CLAIMED, 1)
}
pub fn job_recovered(n: u64) {
    inc(&JOB_RECOVERED, n)
}
pub fn job_succeeded() {
    inc(&JOB_SUCCEEDED, 1)
}
pub fn job_failed(dead: bool) {
    inc(if dead { &JOB_DEAD } else { &JOB_RETRIED }, 1)
}
pub fn process_spawn() {
    inc(&PROCESS_SPAWNS, 1)
}
pub fn buffer_lease() {
    inc(&BUFFER_LEASES, 1)
}
pub fn buffer_grow() {
    inc(&BUFFER_GROWS, 1)
}
pub fn buffer_zeroed(bytes: u64) {
    inc(&BUFFER_ZEROED_BYTES, bytes)
}

const LATENCY_BUCKETS_US: [u64; 14] =
    [100, 250, 500, 1_000, 2_500, 5_000, 10_000, 25_000, 50_000, 100_000, 250_000, 500_000, 1_000_000, u64::MAX];
#[derive(Clone, Debug)]
struct RouteMetric {
    count: u64,
    errors: u64,
    total_us: u128,
    max_us: u64,
    buckets: [u64; 14],
}
impl Default for RouteMetric {
    fn default() -> Self {
        Self { count: 0, errors: 0, total_us: 0, max_us: 0, buckets: [0; 14] }
    }
}
static ROUTES: Lazy<Mutex<BTreeMap<String, RouteMetric>>> = Lazy::new(|| Mutex::new(BTreeMap::new()));
#[derive(Clone, Debug, Default)]
struct SlowSql {
    count: u64,
    total_us: u128,
    max_us: u64,
}
static SLOW_SQL: Lazy<Mutex<BTreeMap<String, SlowSql>>> = Lazy::new(|| Mutex::new(BTreeMap::new()));
static DB_SLOW_THRESHOLD_US: Lazy<u64> = Lazy::new(|| {
    std::env::var("NAS_DB_SLOW_MS").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(25).clamp(1, 60_000) * 1000
});

fn sql_key(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len().min(160));
    let mut quote = false;
    let mut number = false;
    for ch in sql.chars() {
        if out.len() >= 160 {
            break;
        }
        if quote {
            if ch == '\'' {
                quote = false;
                out.push('?')
            }
            continue;
        }
        if ch == '\'' {
            quote = true;
            number = false;
            continue;
        }
        if ch.is_ascii_digit() {
            if !number {
                out.push('#');
                number = true
            }
            continue;
        }
        number = false;
        if ch.is_whitespace() {
            if !out.ends_with(' ') {
                out.push(' ')
            }
        } else {
            out.push(ch.to_ascii_uppercase())
        }
    }
    out.trim().to_owned()
}
pub fn db_profile(sql: &str, duration: Duration) {
    let trimmed = sql.trim_start();
    if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("BEGIN") {
        return;
    }
    if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("COMMIT") {
        db_txn(true);
        return;
    }
    if trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case("ROLLBACK") {
        db_txn(false);
        return;
    }
    let us = u64::try_from(duration.as_micros()).unwrap_or(u64::MAX);
    if us < *DB_SLOW_THRESHOLD_US {
        return;
    }
    db_slow();
    let key = sql_key(sql);
    if key.is_empty() {
        return;
    }
    let mut map = SLOW_SQL.lock().unwrap();
    if map.len() >= 64 && !map.contains_key(&key) {
        return;
    }
    let row = map.entry(key).or_default();
    row.count = row.count.saturating_add(1);
    row.total_us = row.total_us.saturating_add(us as u128);
    row.max_us = row.max_us.max(us);
}
fn slow_sql_snapshot() -> Value {
    let map = SLOW_SQL.lock().unwrap();
    Value::Object(map.iter().map(|(sql,row)|(sql.clone(),json!({"count":row.count,"mean_ms":if row.count==0{0.0}else{row.total_us as f64/row.count as f64/1000.0},"max_ms":row.max_us as f64/1000.0}))).collect())
}

fn dynamic_segment(value: &str) -> bool {
    value.len() >= 16
        && (value.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-' || b == b'_')
            || value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
}
pub fn route_key(method: &str, path: &str) -> String {
    let mut parts = Vec::new();
    for raw in path.split('/').filter(|v| !v.is_empty()).take(8) {
        parts.push(if dynamic_segment(raw) { ":id".to_owned() } else { raw.to_owned() });
    }
    format!("{} /{}", method.to_ascii_uppercase(), parts.join("/"))
}
pub fn route_observe(method: &str, path: &str, status: u16, elapsed: Duration) {
    let micros = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
    let key = route_key(method, path);
    let Ok(mut routes) = ROUTES.try_lock() else {
        inc(&ROUTE_SAMPLES_DROPPED, 1);
        return;
    };
    if routes.len() >= 256 && !routes.contains_key(&key) {
        inc(&ROUTE_SAMPLES_DROPPED, 1);
        return;
    }
    let metric = routes.entry(key).or_default();
    metric.count = metric.count.saturating_add(1);
    metric.errors = metric.errors.saturating_add(u64::from(status >= 500));
    metric.total_us = metric.total_us.saturating_add(micros as u128);
    metric.max_us = metric.max_us.max(micros);
    let index = LATENCY_BUCKETS_US.iter().position(|v| micros <= *v).unwrap_or(LATENCY_BUCKETS_US.len() - 1);
    metric.buckets[index] = metric.buckets[index].saturating_add(1);
}
fn percentile(metric: &RouteMetric, p: u64) -> f64 {
    if metric.count == 0 {
        return 0.0;
    }
    let wanted = (metric.count.saturating_mul(p).saturating_add(99)) / 100;
    let mut seen = 0u64;
    for (index, count) in metric.buckets.iter().enumerate() {
        seen = seen.saturating_add(*count);
        if seen >= wanted {
            return if LATENCY_BUCKETS_US[index] == u64::MAX {
                metric.max_us as f64 / 1000.0
            } else {
                LATENCY_BUCKETS_US[index] as f64 / 1000.0
            };
        }
    }
    metric.max_us as f64 / 1000.0
}
fn route_snapshot() -> Value {
    let routes = ROUTES.lock().unwrap();
    Value::Object(routes.iter().map(|(key,m)|(key.clone(),json!({"count":m.count,"errors":m.errors,"latency_ms":{"mean":if m.count==0{0.0}else{m.total_us as f64/m.count as f64/1000.0},"p50":percentile(m,50),"p95":percentile(m,95),"p99":percentile(m,99),"max":m.max_us as f64/1000.0}}))).collect())
}

pub fn snapshot() -> Value {
    json!({
        "v":2,
        "db":{"logical_open_rw":DB_OPEN_RW.load(Ordering::Relaxed),"logical_open_ro":DB_OPEN_RO.load(Ordering::Relaxed),"physical_open_rw":DB_PHYSICAL_RW.load(Ordering::Relaxed),"physical_open_ro":DB_PHYSICAL_RO.load(Ordering::Relaxed),"pool_hit_rw":DB_POOL_HIT_RW.load(Ordering::Relaxed),"pool_hit_ro":DB_POOL_HIT_RO.load(Ordering::Relaxed),"txn_commit":DB_TXN_COMMIT.load(Ordering::Relaxed),"txn_rollback":DB_TXN_ROLLBACK.load(Ordering::Relaxed),"group_commits":DB_GROUP_COMMITS.load(Ordering::Relaxed),"group_commit_items":DB_GROUP_COMMIT_ITEMS.load(Ordering::Relaxed),"busy":DB_BUSY.load(Ordering::Relaxed),"slow":DB_SLOW.load(Ordering::Relaxed),"slow_queries":slow_sql_snapshot()},
        "content_hash":{"hits":CONTENT_HASH_HIT.load(Ordering::Relaxed),"misses":CONTENT_HASH_MISS.load(Ordering::Relaxed),"bytes_read":CONTENT_HASH_BYTES.load(Ordering::Relaxed)},
        "catalog":{"directory_scans":CATALOG_DIRECTORY_SCANS.load(Ordering::Relaxed),"scope_scans":CATALOG_SCOPE_SCANS.load(Ordering::Relaxed),"entries_seen":CATALOG_ENTRIES.load(Ordering::Relaxed),"stale_served":CATALOG_STALE_SERVED.load(Ordering::Relaxed),"events":CORE_EVENTS.load(Ordering::Relaxed)},
        "http":{"x_accel_responses":X_ACCEL_RESPONSES.load(Ordering::Relaxed),"application_stream_responses":APP_STREAM_RESPONSES.load(Ordering::Relaxed),"application_stream_bytes":APP_STREAM_BYTES.load(Ordering::Relaxed),"share_stream_responses":SHARE_STREAM_RESPONSES.load(Ordering::Relaxed),"route_samples_dropped":ROUTE_SAMPLES_DROPPED.load(Ordering::Relaxed),"routes":route_snapshot()},
        "durability":{"upload_data_syncs":UPLOAD_DATA_SYNCS.load(Ordering::Relaxed),"upload_directory_syncs":UPLOAD_DIR_SYNCS.load(Ordering::Relaxed)},
        "quota":{"enforcement_tree_scans":QUOTA_USAGE_SCANS.load(Ordering::Relaxed),"enforcement_cached_reuse":QUOTA_USAGE_REUSED.load(Ordering::Relaxed)},
        "quota_fast_admits":QUOTA_FAST_ADMITS.load(Ordering::Relaxed),
        "antivirus":{"scans":ANTIVIRUS_SCANS.load(Ordering::Relaxed),"infected":ANTIVIRUS_INFECTED.load(Ordering::Relaxed)},
        "app_installs":APP_INSTALLS.load(Ordering::Relaxed),
        "jobs":{"enqueued":JOB_ENQUEUED.load(Ordering::Relaxed),"claimed":JOB_CLAIMED.load(Ordering::Relaxed),"recovered":JOB_RECOVERED.load(Ordering::Relaxed),"succeeded":JOB_SUCCEEDED.load(Ordering::Relaxed),"retried":JOB_RETRIED.load(Ordering::Relaxed),"dead":JOB_DEAD.load(Ordering::Relaxed)},
        "process_spawns":PROCESS_SPAWNS.load(Ordering::Relaxed),
        "buffers":{"leases":BUFFER_LEASES.load(Ordering::Relaxed),"grows":BUFFER_GROWS.load(Ordering::Relaxed),"zeroed_bytes":BUFFER_ZEROED_BYTES.load(Ordering::Relaxed)}
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn route_histograms_are_bounded_and_normalized() {
        route_observe("GET", "/api/v2/media/assets/1234567890abcdef", 200, Duration::from_millis(7));
        let key = route_key("GET", "/api/v2/media/assets/1234567890abcdef");
        assert!(key.contains(":id"));
        let snap = snapshot();
        assert!(snap["http"]["routes"][&key]["count"].as_u64().unwrap() >= 1);
    }
}
