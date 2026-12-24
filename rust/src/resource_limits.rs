use crate::{config::Config, docker_helper};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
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
/// A helper that obeys any number could be told to starve or to unleash a service.
pub fn allowed_limits(service: &str) -> std::ops::RangeInclusive<u64> {
    base_bytes(service).min(256 * MIB)..=max_bytes(service)
}
pub fn container(service: &str) -> Result<String> {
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
    // Setting the same mode again still changes the folder's ctime, and this runs every second.
    if fs::metadata(&dir)?.permissions().mode() & 0o7777 != 0o1777 {
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o1777))?;
    }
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
    if !matches!(service, PDF | OFFICE) {
        bail!("resource-limit-invalid-service")
    }
    let dir = ensure_root(config)?;
    Ok(dir.join(format!("{prefix}-{service}-{key}.json")))
}
fn state_path(config: &Config, service: &str) -> Result<PathBuf> {
    if !matches!(service, PDF | OFFICE) {
        bail!("resource-limit-invalid-service")
    }
    Ok(ensure_root(config)?.join(format!("state-{service}.json")))
}
pub fn stable_key(raw: &str) -> String {
    hex::encode(crate::security::sha256(raw.as_bytes()))[..32].to_owned()
}
fn clamp(service: &str, bytes: u64) -> u64 {
    bytes.max(base_bytes(service)).min(max_bytes(service))
}

pub struct Lease {
    path: PathBuf,
}
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub async fn acquire(config: &Config, service: &str, bytes: u64, ttl_seconds: i64) -> Result<Lease> {
    let bytes = clamp(service, bytes);
    let key = uuid::Uuid::new_v4().simple().to_string();
    let path = lease_path(config, "lease", service, &key)?;
    atomic_json(&path, &json!({"v":1,"service":service,"bytes":bytes,"expires":now()+ttl_seconds.max(30)}))?;
    crate::jobs::wake(config);
    let wait_ms = env_u64("NAS_RESOURCE_APPLY_WAIT_MS", 4500).clamp(0, 5000);
    if wait_ms > 0 {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let required = lease_requests(config, service, now())
                .ok()
                .map(|requests| aggregate_requests(service, &requests))
                .unwrap_or(bytes)
                .max(bytes);
            if applied_limit(config, service).is_some_and(|limit| limit == 0 || limit >= required) {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
    }
    Ok(Lease { path })
}

pub fn hold(config: &Config, service: &str, key: &str, bytes: u64, ttl_seconds: i64) -> Result<()> {
    let path = lease_path(config, "hold", service, &stable_key(key))?;
    atomic_json(
        &path,
        &json!({"v":1,"service":service,"bytes":clamp(service,bytes),"expires":now()+ttl_seconds.max(30)}),
    )
}
pub fn renew_hold(config: &Config, service: &str, key: &str, ttl_seconds: i64) -> Result<()> {
    let path = lease_path(config, "hold", service, &stable_key(key))?;
    let raw = fs::read(&path)?;
    let mut value: Value = serde_json::from_slice(&raw)?;
    value["expires"] = json!(now() + ttl_seconds.max(30));
    atomic_json(&path, &value)
}
pub fn release_hold(config: &Config, service: &str, key: &str) {
    if let Ok(path) = lease_path(config, "hold", service, &stable_key(key)) {
        let _ = fs::remove_file(path);
    }
}

pub fn pdf_request_bytes(total: u64, operation: &str) -> u64 {
    let heavy = matches!(
        operation,
        "ocr"
            | "compress"
            | "remove_blanks"
            | "redact_text"
            | "file_to_pdf"
            | "pdf_to_images"
            | "pdf_to_word"
            | "pdf_to_presentation"
            | "pdf_to_excel"
            | "pdf_to_markdown"
            | "pdf_to_pdfa"
            | "extract_images"
    );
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
        if !(name.starts_with(&format!("lease-{service}-")) || name.starts_with(&format!("hold-{service}-")))
            || !name.ends_with(".json")
        {
            continue;
        }
        let Some(value) = read_json(&entry.path()) else {
            let _ = fs::remove_file(entry.path());
            continue;
        };
        let expires = value.get("expires").and_then(Value::as_i64).unwrap_or(0);
        let bytes = value.get("bytes").and_then(Value::as_u64).unwrap_or(0);
        if value.get("v").and_then(Value::as_i64) != Some(1)
            || value.get("service").and_then(Value::as_str) != Some(service)
            || expires <= current
            || bytes == 0
        {
            let _ = fs::remove_file(entry.path());
            continue;
        }
        out.push(clamp(service, bytes));
    }
    Ok(out)
}
fn host_safe_ceiling(service: &str, service_usage: u64) -> u64 {
    let text = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mut total = 0u64;
    let mut available = 0u64;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let key = parts.next().unwrap_or("").trim_end_matches(':');
        let value = parts.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0).saturating_mul(1024);
        match key {
            "MemTotal" => total = value,
            "MemAvailable" => available = value,
            _ => {}
        }
    }
    if total == 0 {
        return max_bytes(service);
    }
    let reserve_default = (total / 4).max(1536 * MIB);
    let configured_reserve = env_u64("NAS_RESOURCE_HOST_RESERVE_BYTES", 0);
    let reserve = if configured_reserve == 0 { reserve_default } else { configured_reserve }
        .min(total.saturating_sub(base_bytes(service)));
    let total_ceiling = total.saturating_sub(reserve);
    let free_headroom = available.saturating_sub((reserve / 2).min(available));
    let availability_ceiling = service_usage.saturating_add(free_headroom);
    max_bytes(service).min(total_ceiling).min(availability_ceiling.max(base_bytes(service))).max(base_bytes(service))
}
fn aggregate_requests(service: &str, requests: &[u64]) -> u64 {
    if requests.is_empty() {
        return base_bytes(service);
    }
    let base = base_bytes(service);
    let extra = env_u64("NAS_RESOURCE_CONCURRENT_EXTRA_BYTES", 256 * MIB).clamp(64 * MIB, 2 * GIB);
    let mut sorted = requests.to_vec();
    sorted.sort_unstable_by(|left, right| right.cmp(left));
    let mut total = sorted[0].max(base);
    for request in sorted.into_iter().skip(1) {
        total = total.saturating_add(request.saturating_sub(base).max(extra));
    }
    clamp(service, total)
}
fn pressure_target(current_limit: u64, usage: u64, ceiling: u64) -> u64 {
    if current_limit == 0 {
        return 0;
    }
    let threshold = env_u64("NAS_RESOURCE_PRESSURE_PERCENT", 82).clamp(70, 95);
    if usage.saturating_mul(100) < current_limit.saturating_mul(threshold) {
        return current_limit;
    }
    let step = env_u64("NAS_RESOURCE_PRESSURE_STEP_BYTES", 512 * MIB).clamp(128 * MIB, 4 * GIB);
    current_limit.saturating_add((current_limit / 2).max(step)).min(ceiling)
}
/// When a service last had nobody waiting for memory. Until something asks for memory again it
/// is only looked at every `IDLE_CHECK`, also when the engine did not answer.
#[derive(Default)]
struct Idle {
    since: Option<Instant>,
}
const IDLE_CHECK: Duration = Duration::from_secs(30);
impl Idle {
    fn skip(&mut self, requests: usize) -> bool {
        if requests > 0 {
            self.since = None;
            return false;
        }
        if self.since.is_some_and(|checked| checked.elapsed() < IDLE_CHECK) {
            return true;
        }
        self.since = Some(Instant::now());
        false
    }
}
fn reconcile_service(config: &Config, service: &str, idle_state: &mut Idle) -> Result<()> {
    let current_time = now();
    let requests = lease_requests(config, service, current_time)?;
    if idle_state.skip(requests.len()) {
        return Ok(());
    }
    let state_path = state_path(config, service)?;
    let previous = read_json(&state_path)
        .unwrap_or_else(|| json!({"v":1,"service":service,"limit":0,"active":0,"last_busy":current_time,"updated":0}));
    let previous_active = previous.get("active").and_then(Value::as_u64).unwrap_or(0);
    let mut last_busy = previous.get("last_busy").and_then(Value::as_i64).unwrap_or(current_time);
    let active = requests.len() as u64;
    if active == 0 && previous_active > 0 {
        last_busy = current_time;
    }
    let idle = env_u64("NAS_RESOURCE_IDLE_SECONDS", 300).clamp(5, 3600) as i64;
    let requested = aggregate_requests(service, &requests);
    let memory = docker_helper::memory(service)?;
    let current_limit = memory.limit;
    let usage = memory.usage.unwrap_or(0);
    let ceiling = host_safe_ceiling(service, usage);
    let mut active_target = requested.min(ceiling);
    if active > 0 {
        active_target = active_target.max(pressure_target(current_limit, usage, ceiling)).min(ceiling);
    }
    let desired = if active > 0 {
        if current_limit == 0 { active_target } else { current_limit.max(active_target) }
    } else if current_time - last_busy >= idle {
        base_bytes(service)
    } else if current_limit == 0 {
        base_bytes(service)
    } else {
        current_limit
    };
    let mut resulting = current_limit;
    if desired != current_limit {
        let raising = current_limit == 0 || desired > current_limit;
        let safe = if raising {
            desired >= usage.saturating_add(128 * MIB)
        } else {
            usage <= desired.saturating_mul(85) / 100
        };
        if safe {
            docker_helper::set_memory(service, desired)?;
            resulting = desired;
        }
    }
    let next =
        json!({"v":1,"service":service,"limit":resulting,"active":active,"last_busy":last_busy,"updated":current_time});
    let materially_changed = previous.get("limit") != next.get("limit")
        || previous_active != active
        || previous.get("last_busy") != next.get("last_busy");
    if materially_changed {
        atomic_json(&state_path, &next)?;
    }
    Ok(())
}
/// Follows the requests in the lease folder on a thread of its own: a backup that keeps the
/// maintenance loop busy for an hour must not hold back a document that needs memory now.
pub fn spawn_reconciler(config: Config) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    std::thread::Builder::new().name("shnas-resource-limits".into()).spawn(move || {
        let mut wake = {
            let _entered = runtime.enter();
            crate::jobs::WakeListener::new(&config)
        };
        // Their features have the same names. This process starts again when the choice changes.
        let mut services = [PDF, OFFICE].map(|name| (name, Idle::default()));
        let chosen = |name: &str| crate::components::has(name);
        loop {
            if !crate::lifecycle::is_read_only(&config) {
                for (service, idle_state) in services.iter_mut().filter(|(name, _)| chosen(name)) {
                    if let Err(error) = reconcile_service(&config, service, idle_state) {
                        eprintln!("resource limit reconciliation failed for {service}: {error:#}")
                    }
                }
            }
            // Every queued job sends the same hint, so a burst of them is taken together.
            runtime.block_on(async {
                wake.wait(Duration::from_secs(1)).await;
                tokio::time::sleep(Duration::from_millis(50)).await
            });
        }
    })?;
    Ok(())
}

const WORK_MEMORY_UNIT: u64 = 128 * MIB;

#[derive(Clone, Copy, Debug)]
struct WorkBudget {
    cpu: usize,
    memory: usize,
    io: usize,
    reserve_cpu: usize,
    reserve_memory: usize,
    reserve_io: usize,
}

impl WorkBudget {
    fn defaults() -> Self {
        let cpu = env_u64("NAS_WORK_CPU_SLOTS", 2).clamp(1, 32) as usize;
        let memory = env_u64("NAS_WORK_MEMORY_BYTES", 8 * GIB)
            .clamp(WORK_MEMORY_UNIT, 64 * GIB)
            .div_ceil(WORK_MEMORY_UNIT) as usize;
        let io = env_u64("NAS_WORK_IO_SLOTS", 4).clamp(1, 32) as usize;
        Self {
            cpu,
            memory,
            io,
            reserve_cpu: usize::from(cpu > 1),
            reserve_memory: (memory / 4).max(1).min(memory.saturating_sub(1)),
            reserve_io: usize::from(io > 1),
        }
    }
}

/// Persistent capacity avoids different container environments independently
/// deciding how much shared capacity exists. Change it with a reviewed config
/// migration; admission settings describe reservations, not observed RSS.
pub fn migrate_work_budget(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE work_resource_budget(singleton INTEGER PRIMARY KEY CHECK(singleton=1),cpu_slots INTEGER NOT NULL CHECK(cpu_slots BETWEEN 1 AND 32),memory_units INTEGER NOT NULL CHECK(memory_units BETWEEN 1 AND 512),io_slots INTEGER NOT NULL CHECK(io_slots BETWEEN 1 AND 32),reserve_cpu INTEGER NOT NULL CHECK(reserve_cpu>=0 AND reserve_cpu<cpu_slots),reserve_memory INTEGER NOT NULL CHECK(reserve_memory>=0 AND reserve_memory<memory_units),reserve_io INTEGER NOT NULL CHECK(reserve_io>=0 AND reserve_io<io_slots));")?;
    let budget = WorkBudget::defaults();
    tx.execute("INSERT INTO work_resource_budget(singleton,cpu_slots,memory_units,io_slots,reserve_cpu,reserve_memory,reserve_io) VALUES(1,?,?,?,?,?,?)",
        rusqlite::params![budget.cpu as i64,budget.memory as i64,budget.io as i64,budget.reserve_cpu as i64,budget.reserve_memory as i64,budget.reserve_io as i64])?;
    Ok(())
}

fn work_budget(config: &Config) -> Result<WorkBudget> {
    let conn = crate::db::open_readonly(&config.db)?;
    Ok(conn.query_row("SELECT cpu_slots,memory_units,io_slots,reserve_cpu,reserve_memory,reserve_io FROM work_resource_budget WHERE singleton=1", [], |row| {
        Ok(WorkBudget { cpu: row.get::<_,i64>(0)? as usize, memory: row.get::<_,i64>(1)? as usize,
            io: row.get::<_,i64>(2)? as usize, reserve_cpu: row.get::<_,i64>(3)? as usize,
            reserve_memory: row.get::<_,i64>(4)? as usize, reserve_io: row.get::<_,i64>(5)? as usize })
    })?)
}

#[derive(Clone, Copy)]
struct WorkRequest {
    interactive: bool,
    cpu: usize,
    memory: usize,
    io: usize,
}

fn work_request(kind: &str) -> Result<WorkRequest> {
    // These are admission estimates. Each native converter also
    // receives its own hard process limits; container RSS/PID caps remain the
    // outer enforcement boundary, especially for delegated renderer services.
    let (interactive, cpu, memory, io) = match kind {
        "media.derivative" | "interactive.preview" => (true, 1, 4, 1),
        "fulltext.extract" => (false, 1, 4, 1),
        "catalog.reconcile" | "media.index" | "quota.observe" => (false, 0, 2, 1),
        "antivirus.scan" => (false, 1, 4, 1),
        "storage.native" | "storage.move" => (false, 1, 8, 1),
        "archive.dedup" | "maintenance.backup" => (false, 1, 4, 1),
        "maintenance.snapshot" => (false, 0, 2, 1),
        _ => bail!("resource-budget-invalid-work"),
    };
    Ok(WorkRequest { interactive, cpu, memory, io })
}

fn work_lock_root(config: &Config) -> Result<PathBuf> {
    let mut directory = config.db.as_os_str().to_os_string();
    directory.push(".work-budget");
    let directory = PathBuf::from(directory);
    let created = match fs::DirBuilder::new().mode(0o700).create(&directory) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(error) => return Err(error.into()),
    };
    let owner = fs::symlink_metadata(&config.db)?;
    if created && unsafe { libc::geteuid() } == 0 {
        // Administrative commands can run as root against a NAS-owned DB.
        // Their first wake/snapshot must not strand workers behind a root-only
        // directory. Inherit the DB owner; never broaden directory access.
        let handle = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&directory)?;
        if unsafe { libc::fchown(handle.as_raw_fd(), owner.uid(), owner.gid()) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    let metadata = fs::symlink_metadata(&directory)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() || metadata.permissions().mode() & 0o077 != 0 {
        bail!("resource-budget-unsafe-directory");
    }
    if metadata.uid() != owner.uid() {
        bail!("resource-budget-owner-mismatch");
    }
    Ok(directory)
}

fn lock_file(directory: &Path, name: &str) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(directory.join(name))?;
    let owner = fs::symlink_metadata(directory)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 || metadata.permissions().mode() & 0o077 != 0 {
        bail!("resource-budget-unsafe-lock");
    }
    if metadata.uid() != owner.uid() {
        if unsafe { libc::geteuid() } != 0 || metadata.uid() != 0 {
            bail!("resource-budget-owner-mismatch");
        }
        if unsafe { libc::fchown(file.as_raw_fd(), owner.uid(), owner.gid()) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(file)
}

fn lock_nonblocking(file: &File) -> Result<bool> {
    let code = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if code == 0 {
        return Ok(true);
    }
    let error = std::io::Error::last_os_error();
    if error.kind() == std::io::ErrorKind::WouldBlock {
        return Ok(false);
    }
    Err(error.into())
}

/// Kernel-owned advisory locks are held for the complete task. They are not
/// freed just because a wall-clock lease expired: a paused but live worker must
/// continue consuming capacity. Closing the descriptors or process death frees
/// the reservation automatically, without a stale JSON lease or cleanup timer.
pub struct WorkPermit {
    _locks: Vec<File>,
}

fn take_slots(
    directory: &Path,
    locks: &mut Vec<File>,
    name: &str,
    total: usize,
    reserve: usize,
    needed: usize,
    interactive: bool,
) -> Result<()> {
    let common = total.saturating_sub(reserve);
    let available = if interactive { total } else { common };
    if needed > available {
        bail!("resource-budget-too-small");
    }
    let order = if interactive {
        (common..total).chain(0..common).collect::<Vec<_>>()
    } else {
        (0..common).collect::<Vec<_>>()
    };
    let mut acquired = 0;
    for slot in order {
        if acquired == needed {
            break;
        }
        let file = lock_file(directory, &format!("{name}-{slot}.lock"))?;
        if lock_nonblocking(&file)? {
            locks.push(file);
            acquired += 1;
        }
    }
    if acquired != needed {
        bail!("resource-budget-busy");
    }
    Ok(())
}

fn try_work_request(config: &Config, budget: WorkBudget, request: WorkRequest) -> Result<WorkPermit> {
    let directory = work_lock_root(config)?;
    let allocator = lock_file(&directory, "allocator.lock")?;
    if !lock_nonblocking(&allocator)? {
        bail!("resource-budget-busy");
    }
    let mut locks = Vec::new();
    // Partial acquisitions are dropped together on failure while the short
    // allocator lock prevents two workers holding disjoint partial budgets.
    take_slots(&directory, &mut locks, "cpu", budget.cpu, budget.reserve_cpu, request.cpu, request.interactive)?;
    take_slots(
        &directory,
        &mut locks,
        "memory",
        budget.memory,
        budget.reserve_memory,
        request.memory,
        request.interactive,
    )?;
    take_slots(&directory, &mut locks, "io", budget.io, budget.reserve_io, request.io, request.interactive)?;
    drop(allocator);
    Ok(WorkPermit { _locks: locks })
}

pub async fn acquire_work(config: &Config, kind: &str, wait: Duration) -> Result<WorkPermit> {
    let request = work_request(kind)?;
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let config = config.clone();
        let result = tokio::task::spawn_blocking(move || {
            let budget = work_budget(&config)?;
            try_work_request(&config, budget, request)
        })
        .await
        .context("resource-budget-worker-failed")?;
        match result {
            Ok(permit) => return Ok(permit),
            Err(error) if error.to_string() == "resource-budget-busy" => {}
            Err(error) => return Err(error),
        }
        if tokio::time::Instant::now() >= deadline {
            bail!("resource-budget-busy");
        }
        tokio::time::sleep_until((tokio::time::Instant::now() + Duration::from_millis(25)).min(deadline)).await;
    }
}

pub fn work_snapshot(config: &Config) -> Result<Value> {
    let budget = work_budget(config)?;
    let directory = work_lock_root(config)?;
    let occupied = |name: &str, count: usize| -> Result<usize> {
        let mut active = 0;
        for slot in 0..count {
            let file = lock_file(&directory, &format!("{name}-{slot}.lock"))?;
            if !lock_nonblocking(&file)? {
                active += 1;
            }
        }
        Ok(active)
    };
    Ok(json!({"v":1,"scope":"shared-database-workers","enforcement":"cross-process-admission",
        "kernel_rss_enforcement":false,"cpu_slots":{"capacity":budget.cpu,"active":occupied("cpu",budget.cpu)?,"interactive_reserved":budget.reserve_cpu},
        "memory_reservations":{"capacity_bytes":budget.memory as u64*WORK_MEMORY_UNIT,"active_bytes":occupied("memory",budget.memory)? as u64*WORK_MEMORY_UNIT,"interactive_reserved_bytes":budget.reserve_memory as u64*WORK_MEMORY_UNIT},
        "io_slots":{"capacity":budget.io,"active":occupied("io",budget.io)?,"interactive_reserved":budget.reserve_io}}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn work_fixture() -> (tempfile::TempDir, Config, WorkBudget) {
        let directory = tempfile::tempdir().unwrap();
        let config = Config::test(directory.path());
        crate::db::initialize(&config).unwrap();
        let budget = WorkBudget { cpu: 2, memory: 8, io: 2, reserve_cpu: 1, reserve_memory: 4, reserve_io: 1 };
        crate::db::open(&config.db).unwrap().execute("UPDATE work_resource_budget SET cpu_slots=2,memory_units=8,io_slots=2,reserve_cpu=1,reserve_memory=4,reserve_io=1 WHERE singleton=1",[]).unwrap();
        (directory, config, budget)
    }

    #[test]
    fn background_saturation_preserves_interactive_cpu_memory_and_io() {
        let (_directory, config, budget) = work_fixture();
        let background = try_work_request(&config, budget, work_request("fulltext.extract").unwrap()).unwrap();
        assert!(try_work_request(&config, budget, work_request("antivirus.scan").unwrap()).is_err());
        let interactive = try_work_request(&config, budget, work_request("interactive.preview").unwrap()).unwrap();
        let snapshot = work_snapshot(&config).unwrap();
        assert_eq!(snapshot["cpu_slots"]["active"], 2);
        assert_eq!(snapshot["memory_reservations"]["active_bytes"], 8 * WORK_MEMORY_UNIT);
        assert_eq!(snapshot["io_slots"]["active"], 2);
        assert_eq!(snapshot["kernel_rss_enforcement"], false);
        assert!(try_work_request(&config, budget, work_request("interactive.preview").unwrap()).is_err());
        drop(background);
        let next = try_work_request(&config, budget, work_request("antivirus.scan").unwrap()).unwrap();
        drop((interactive, next));
        assert_eq!(work_snapshot(&config).unwrap()["memory_reservations"]["active_bytes"], 0);
    }

    #[test]
    fn a_later_memory_failure_rolls_back_the_already_acquired_cpu_slots() {
        let (_directory, config, _) = work_fixture();
        let budget = WorkBudget { cpu: 2, memory: 4, io: 1, reserve_cpu: 0, reserve_memory: 0, reserve_io: 0 };
        let blocker =
            try_work_request(&config, budget, WorkRequest { interactive: false, cpu: 0, memory: 4, io: 0 }).unwrap();
        assert!(
            try_work_request(&config, budget, WorkRequest { interactive: false, cpu: 1, memory: 1, io: 1 }).is_err()
        );
        let all_cpu =
            try_work_request(&config, budget, WorkRequest { interactive: false, cpu: 2, memory: 0, io: 0 }).unwrap();
        drop((blocker, all_cpu));
        assert!(
            try_work_request(&config, budget, WorkRequest { interactive: false, cpu: 2, memory: 4, io: 1 }).is_ok()
        );
    }

    #[tokio::test]
    async fn cancelled_waiters_do_not_leak_slots_and_cancelled_joins_do_not_free_live_work() {
        let (_directory, config, _) = work_fixture();
        let permit = acquire_work(&config, "fulltext.extract", Duration::from_secs(1)).await.unwrap();
        assert!(
            tokio::time::timeout(
                Duration::from_millis(40),
                acquire_work(&config, "antivirus.scan", Duration::from_secs(2))
            )
            .await
            .is_err()
        );
        let (release, receive) = std::sync::mpsc::channel();
        let (started, ready) = tokio::sync::oneshot::channel();
        let (finished, done) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let _ = started.send(());
            let _ = receive.recv();
            drop(_permit);
            let _ = finished.send(());
        });
        ready.await.unwrap();
        task.abort();
        drop(task);
        assert!(
            acquire_work(&config, "antivirus.scan", Duration::from_millis(30)).await.is_err(),
            "aborting a join must not free a still-running converter reservation"
        );
        release.send(()).unwrap();
        done.await.unwrap();
        assert!(acquire_work(&config, "antivirus.scan", Duration::from_secs(1)).await.is_ok());
    }

    /// This helper runs only when explicitly re-executed by the process-death
    /// test below. A fresh test process avoids doing Rust/SQLite work after
    /// fork from a multithreaded test harness.
    #[test]
    fn work_budget_process_helper() {
        let Some(root) = std::env::var_os("SHNAS_TEST_BUDGET_ROOT") else { return };
        let config = Config::test(Path::new(&root));
        let _permit =
            try_work_request(&config, work_budget(&config).unwrap(), work_request("fulltext.extract").unwrap())
                .unwrap();
        let job = crate::jobs::claim(&config, "fulltext.extract", "process-holder", 60).unwrap().unwrap();
        fs::write(Path::new(&root).join("holder-ready.tmp"), job.fence.to_string()).unwrap();
        fs::rename(Path::new(&root).join("holder-ready.tmp"), Path::new(&root).join("holder-ready")).unwrap();
        let mut byte = [0u8; 1];
        let _ = std::io::Read::read(&mut std::io::stdin(), &mut byte);
    }

    #[test]
    fn expired_job_lease_does_not_release_a_paused_process_budget_but_process_death_does() {
        let (directory, config, budget) = work_fixture();
        let id = crate::jobs::enqueue(&config, "fulltext.extract", None, &json!({"namespace":"home:a"}), 3).unwrap();
        struct Holder(std::process::Child);
        impl Drop for Holder {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut holder = Holder(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "resource_limits::tests::work_budget_process_helper", "--test-threads=1"])
                .env("SHNAS_TEST_BUDGET_ROOT", directory.path())
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        let ready = directory.path().join("holder-ready");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !ready.exists() {
            assert!(holder.0.try_wait().unwrap().is_none(), "budget holder exited before acquiring its reservation");
            assert!(std::time::Instant::now() < deadline, "budget holder did not become ready");
            std::thread::sleep(Duration::from_millis(5));
        }
        let old_fence = fs::read_to_string(&ready).unwrap().parse::<i64>().unwrap();
        let pid = i32::try_from(holder.0.id()).unwrap();
        assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
        crate::db::open(&config.db)
            .unwrap()
            .execute("UPDATE core_jobs SET lease_expires=0 WHERE id=?", rusqlite::params![id])
            .unwrap();
        assert_eq!(crate::jobs::recover(&config).unwrap(), 1);
        assert!(
            try_work_request(&config, budget, work_request("fulltext.extract").unwrap()).is_err(),
            "lease expiry must not overcommit a paused native task"
        );
        holder.0.kill().unwrap();
        holder.0.wait().unwrap();
        let _reclaimed = try_work_request(&config, budget, work_request("fulltext.extract").unwrap())
            .expect("kernel must release all dead-process reservations without a cleanup timer");
        crate::db::open(&config.db)
            .unwrap()
            .execute("UPDATE core_jobs SET retry_at=0 WHERE id=?", rusqlite::params![id])
            .unwrap();
        let retry = crate::jobs::claim(&config, "fulltext.extract", "replacement", 60).unwrap().unwrap();
        assert!(retry.fence > old_fence);
        assert!(crate::jobs::succeed(&config, &retry, "replacement").unwrap());
    }

    #[test]
    fn resource_lock_symlinks_and_hardlinks_are_rejected() {
        let (directory, config, budget) = work_fixture();
        let locks = work_lock_root(&config).unwrap();
        let outside = directory.path().join("unrelated");
        fs::write(&outside, "must stay unchanged").unwrap();
        std::os::unix::fs::symlink(&outside, locks.join("allocator.lock")).unwrap();
        assert!(try_work_request(&config, budget, work_request("fulltext.extract").unwrap()).is_err());
        fs::remove_file(locks.join("allocator.lock")).unwrap();
        fs::hard_link(&outside, locks.join("allocator.lock")).unwrap();
        assert!(try_work_request(&config, budget, work_request("fulltext.extract").unwrap()).is_err());
        assert_eq!(fs::read_to_string(&outside).unwrap(), "must stay unchanged");
    }

    #[test]
    fn tiers_are_monotonic() {
        for service in [PDF, OFFICE] {
            assert!(base_bytes(service) <= medium_bytes(service));
            assert!(medium_bytes(service) <= max_bytes(service));
        }
    }
    #[test]
    fn pdf_heavy_scales() {
        assert!(pdf_request_bytes(8 * MIB, "merge") < pdf_request_bytes(8 * MIB, "ocr"));
        assert!(pdf_request_bytes(600 * MIB, "merge") > pdf_request_bytes(80 * MIB, "merge"));
        assert!(pdf_request_bytes(3 * GIB, "ocr") > 3 * GIB);
    }
    #[test]
    fn office_scales() {
        assert_eq!(office_request_bytes(8 * MIB, false), base_bytes(OFFICE));
        assert!(office_request_bytes(8 * MIB, true) >= 2 * GIB);
        assert!(office_request_bytes(300 * MIB, false) > office_request_bytes(80 * MIB, false));
        assert!(office_request_bytes(2 * GIB, true) > 2 * GIB);
    }
    #[test]
    fn concurrent_requests_add_headroom() {
        let request = medium_bytes(OFFICE);
        assert_eq!(aggregate_requests(OFFICE, &[request]), request);
        assert!(aggregate_requests(OFFICE, &[request, request]) > request);
    }
    #[test]
    fn pressure_grows_near_limit() {
        let limit = 2 * GIB;
        let ceiling = 4 * GIB;
        assert_eq!(pressure_target(limit, limit / 2, ceiling), limit);
        assert!(pressure_target(limit, limit * 9 / 10, ceiling) > limit);
    }
    #[test]
    fn looking_for_requests_leaves_the_folder_untouched() {
        let directory = tempfile::tempdir().unwrap();
        let config = Config::test(directory.path());
        assert!(lease_requests(&config, PDF, now()).unwrap().is_empty());
        let stamp = || {
            let meta = fs::metadata(root(&config)).unwrap();
            assert_eq!(meta.mode() & 0o7777, 0o1777);
            (meta.ctime(), meta.ctime_nsec())
        };
        let before = stamp();
        std::thread::sleep(Duration::from_millis(30));
        assert!(lease_requests(&config, PDF, now()).unwrap().is_empty());
        state_path(&config, PDF).unwrap();
        assert_eq!(stamp(), before);
    }
    #[test]
    fn an_idle_service_is_checked_rarely_and_a_request_ends_that_at_once() {
        let mut idle = Idle::default();
        assert!(!idle.skip(0));
        assert!(idle.skip(0));
        assert!(!idle.skip(1));
        assert!(!idle.skip(1));
        assert!(!idle.skip(0), "the end of a request has to be recorded");
        assert!(idle.skip(0));
        idle.since = Instant::now().checked_sub(IDLE_CHECK);
        assert!(!idle.skip(0));
    }
}
