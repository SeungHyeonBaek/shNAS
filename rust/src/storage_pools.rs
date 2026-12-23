//! Storage pool planning and validation.
//!
//! shNAS runs its API in an unprivileged container, so this module never touches
//! block devices. It validates operator intent and records it; a host-side agent
//! (scripts/storage_pool_agent.py) is the only component that runs mdadm.
//! Keeping the decision logic here as pure functions means the dangerous part
//! (device selection) is unit-testable without root.

use serde_json::{Value, json};

/// A candidate block device as reported by the host agent inventory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    pub size_bytes: u64,
    /// True when the device (or one of its parents) currently backs a mounted
    /// filesystem. Those are never eligible: consuming them destroys data.
    pub in_use: bool,
    /// True when the device holds the root filesystem. Stronger signal than
    /// in_use, reported separately so the rejection reason is precise.
    pub system: bool,
    /// Pool id when this device is already claimed by a shNAS pool.
    pub pool_id: Option<String>,
}

/// RAID levels shNAS can create. Linear is included because concatenation is
/// legitimately useful for scratch space, but it reports no redundancy so the
/// UI can warn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Raid0,
    Raid1,
    Raid5,
    Raid6,
    Raid10,
    Linear,
    /// Two checksummed copies of everything on any mix of disks, kept by Btrfs instead of mdadm.
    Healing,
}

/// The level of a row of storage_pools.
pub const LEVEL_SQL: &str = "CASE engine WHEN 'btrfs' THEN 'healing' ELSE level END";

impl Level {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "raid0" => Some(Level::Raid0),
            "raid1" => Some(Level::Raid1),
            "raid5" => Some(Level::Raid5),
            "raid6" => Some(Level::Raid6),
            "raid10" => Some(Level::Raid10),
            "linear" => Some(Level::Linear),
            "healing" => Some(Level::Healing),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Raid0 => "raid0",
            Level::Raid1 => "raid1",
            Level::Raid5 => "raid5",
            Level::Raid6 => "raid6",
            Level::Raid10 => "raid10",
            Level::Linear => "linear",
            Level::Healing => "healing",
        }
    }

    /// Minimum member count. mdadm would reject smaller sets itself, but we fail
    /// early with a specific code instead of surfacing a raw mdadm message.
    pub fn min_devices(self) -> usize {
        match self {
            Level::Raid0 | Level::Linear => 2,
            Level::Raid1 | Level::Healing => 2,
            Level::Raid5 => 3,
            Level::Raid6 => 4,
            Level::Raid10 => 4,
        }
    }

    /// How many member failures the array survives.
    pub fn fault_tolerance(self, members: usize) -> usize {
        match self {
            Level::Raid0 | Level::Linear => 0,
            // A 3-way mirror survives two losses.
            Level::Raid1 => members.saturating_sub(1),
            Level::Raid5 | Level::Healing => 1,
            Level::Raid6 => 2,
            // Two mirrored pairs can survive one loss per pair in the lucky
            // case, but the guaranteed floor is 1.
            Level::Raid10 => 1,
        }
    }

    /// (engine, level) as they are stored.
    pub fn stored(self) -> (&'static str, &'static str) {
        if self == Level::Healing { ("btrfs", "raid1") } else { ("md", self.as_str()) }
    }

    pub fn requires_even_members(self) -> bool {
        matches!(self, Level::Raid10)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capacity {
    /// Estimated array bytes before metadata, alignment and filesystem overhead.
    pub usable: u64,
    /// Sum of all member sizes.
    pub raw: u64,
    /// Bytes spent on mirrors or parity.
    pub redundancy: u64,
    /// Bytes unreachable because members differ in size.
    pub wasted: u64,
}

impl Capacity {
    pub fn to_json(self) -> Value {
        json!({
            "usable": self.usable,
            "raw": self.raw,
            "redundancy": self.redundancy,
            "wasted": self.wasted,
            "estimated": true,
            "measured": false,
            "excluded_overhead": ["md-metadata", "partition-and-chunk-alignment", "filesystem-metadata", "reserved-space"],
        })
    }
}

/// An upper estimate using whole inventory-device sizes. The actual md array
/// and filesystem capacity must be measured after creation. Linux md RAID0
/// uses smaller stripe zones after a shorter member ends; unlike RAID5/6 it
/// can use the remaining space on larger members (subject to chunk alignment).
/// See drivers/md/raid0.c:raid0_size and the md(4) RAID0 section.
pub fn capacity(level: Level, sizes: &[u64]) -> Result<Capacity, &'static str> {
    if sizes.is_empty() {
        return Ok(Capacity { usable: 0, raw: 0, redundancy: 0, wasted: 0 });
    }
    let total = sizes.iter().try_fold(0u64, |sum, size| sum.checked_add(*size)).ok_or(ERR_CAPACITY_OVERFLOW)?;
    let min = sizes.iter().copied().min().unwrap_or(0);
    let n = u64::try_from(sizes.len()).map_err(|_| ERR_CAPACITY_OVERFLOW)?;
    if level == Level::Healing {
        // The two copies are on different disks, so the largest disk can only use what the others mirror.
        let usable = (total / 2).min(total - sizes.iter().copied().max().unwrap_or(0));
        return Ok(Capacity { usable, raw: total, redundancy: usable, wasted: total - 2 * usable });
    }
    let uniform = min.checked_mul(n).ok_or(ERR_CAPACITY_OVERFLOW)?;
    let usable = match level {
        Level::Linear | Level::Raid0 => total,
        Level::Raid1 | Level::Healing => min,
        Level::Raid5 => min.checked_mul(n.saturating_sub(1)).ok_or(ERR_CAPACITY_OVERFLOW)?,
        Level::Raid6 => min.checked_mul(n.saturating_sub(2)).ok_or(ERR_CAPACITY_OVERFLOW)?,
        // The host agent creates the default two-copy near layout.
        Level::Raid10 => min.checked_mul(n / 2).ok_or(ERR_CAPACITY_OVERFLOW)?,
    };
    let wasted = if matches!(level, Level::Linear | Level::Raid0) { 0 } else { total - uniform };
    let redundancy = total - usable - wasted;
    Ok(Capacity { usable, raw: total, redundancy, wasted })
}

/// Product support is distinct from an engine's theoretical capabilities.
/// Existing ZFS datasets have native adapters, but this mdadm pool agent does
/// not create/reshape a ZFS pool or implement an SHR-style allocator.
pub fn support_matrix() -> Value {
    json!({"v":1,"capacity_model":"whole-device-estimate-before-overhead","hardware_verified":false,
    "engines":[
        {"engine":"mdadm","implemented":true,"create_levels":["raid0","raid1","raid5","raid6","raid10","linear"],
         "capacity_grow_levels":["raid5","raid6","linear"],"replacement":true,
         "filesystems":["ext4","xfs","btrfs"],"filesystem_resize":["ext4","xfs","btrfs"],
         "raid10_layout":"near-2-even-members","mixed_size":{"raid0":"strip-zones","linear":"concatenation","raid1_5_6_10":"smallest-member"},
         "shr_allocator":false,"rollback_after_reshape":false,"execution_revalidates_devices":true},
        {"engine":"btrfs","implemented":true,"create_levels":["healing"],"capacity_grow_levels":["healing"],"replacement":true,
         "filesystems":["btrfs"],"filesystem_resize":["btrfs"],"mixed_size":{"healing":"two-copies-on-different-disks"},"repairs_damaged_blocks":true},
        {"engine":"zfs","implemented":false,"potential_levels":["stripe","mirror","raidz1","raidz2","raidz3"],
         "create_levels":[],"capacity_grow_levels":[],"replacement":false,
         "native_existing_dataset_adapter":true,"reason":"zpool-create-and-topology-agent-not-implemented"}
    ]})
}

/// Rejection reasons. These strings are stable API error codes.
pub const ERR_UNKNOWN_LEVEL: &str = "storage-pool-unknown-level";
pub const ERR_TOO_FEW: &str = "storage-pool-too-few-devices";
pub const ERR_ODD_MEMBERS: &str = "storage-pool-odd-members";
pub const ERR_DUPLICATE: &str = "storage-pool-duplicate-device";
pub const ERR_UNKNOWN_DEVICE: &str = "storage-pool-unknown-device";
pub const ERR_SYSTEM_DEVICE: &str = "storage-pool-system-device";
pub const ERR_DEVICE_IN_USE: &str = "storage-pool-device-in-use";
pub const ERR_ALREADY_CLAIMED: &str = "storage-pool-device-claimed";
pub const ERR_ZERO_SIZE: &str = "storage-pool-zero-size-device";
pub const ERR_NAME_INVALID: &str = "storage-pool-invalid-name";
pub const ERR_CAPACITY_OVERFLOW: &str = "storage-pool-capacity-overflow";
pub const ERR_EXISTING_LAYOUT: &str = "storage-pool-invalid-existing-layout";

/// A validated pool creation request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub name: String,
    pub level: Level,
    pub members: Vec<Device>,
    pub capacity: Capacity,
}

/// Pool names become mdadm array names and mount directories, so restrict them
/// to a conservative character set rather than escaping later.
pub fn valid_name(value: &str) -> bool {
    let len = value.chars().count();
    if len == 0 || len > 32 {
        return false;
    }
    let first = value.chars().next().unwrap_or('-');
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    value.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Validate a creation request against the host device inventory.
///
/// The inventory is what the host agent last reported. Requests naming a device
/// absent from it are rejected rather than passed through, because a stale UI
/// must not be able to hand mdadm an arbitrary path.
pub fn plan_create(name: &str, level: &str, requested: &[String], inventory: &[Device]) -> Result<Plan, &'static str> {
    if !valid_name(name) {
        return Err(ERR_NAME_INVALID);
    }
    let level = Level::parse(level).ok_or(ERR_UNKNOWN_LEVEL)?;

    let mut seen = std::collections::BTreeSet::new();
    for device in requested {
        if !seen.insert(device.as_str()) {
            return Err(ERR_DUPLICATE);
        }
    }

    if requested.len() < level.min_devices() {
        return Err(ERR_TOO_FEW);
    }
    if level.requires_even_members() && requested.len() % 2 != 0 {
        return Err(ERR_ODD_MEMBERS);
    }

    let mut members = Vec::with_capacity(requested.len());
    for wanted in requested {
        let found = inventory.iter().find(|d| &d.name == wanted).ok_or(ERR_UNKNOWN_DEVICE)?;
        // Order matters: a device can be both system and in_use, and the system
        // reason is the more useful one to report.
        if found.system {
            return Err(ERR_SYSTEM_DEVICE);
        }
        if found.pool_id.is_some() {
            return Err(ERR_ALREADY_CLAIMED);
        }
        if found.in_use {
            return Err(ERR_DEVICE_IN_USE);
        }
        if found.size_bytes == 0 {
            return Err(ERR_ZERO_SIZE);
        }
        members.push(found.clone());
    }

    let sizes: Vec<u64> = members.iter().map(|d| d.size_bytes).collect();
    let capacity = capacity(level, &sizes)?;
    Ok(Plan { name: name.to_owned(), level, members, capacity })
}

/// Every operation the pool intent queue accepts.
///
/// This is the single source of truth. The schema CHECK constraint is generated
/// from it, and a test asserts the deployed constraint matches. Adding an
/// operation to the API without updating the schema has now shipped twice
/// (attach in schema 66, grow in 67), both times passing every unit test and
/// failing only in production, so the coupling is made explicit here.
pub const POOL_OPERATIONS: &[&str] =
    &["create", "add-spare", "fail-device", "remove-device", "scrub", "delete", "attach", "detach", "grow"];

/// The operation list rendered as a SQL IN list, for the schema constraint.
pub fn operation_sql_list() -> String {
    POOL_OPERATIONS.iter().map(|op| format!("'{op}'")).collect::<Vec<_>>().join(",")
}

pub fn is_pool_operation(value: &str) -> bool {
    POOL_OPERATIONS.contains(&value)
}
/// Whether a level can absorb a new member and grow the filesystem.
///
/// mdadm reshapes raid1/5/6 and grows linear by concatenation. raid0 reshape
/// exists but has no redundancy to protect the data while it runs, and raid10
/// reshape is restricted enough in mdadm that offering it here would promise
/// more than the agent can deliver. Both are refused rather than attempted.
pub fn can_grow(level: Level) -> bool {
    matches!(level, Level::Raid1 | Level::Raid5 | Level::Raid6 | Level::Linear | Level::Healing)
}

pub const ERR_GROW_UNSUPPORTED: &str = "storage-pool-grow-unsupported";
pub const ERR_GROW_NO_GAIN: &str = "storage-pool-grow-no-gain";
pub const ERR_GROW_DEGRADED: &str = "storage-pool-grow-degraded";
pub const ERR_SPARE_NOT_REDUNDANT: &str = "storage-pool-spare-not-redundant";

/// A validated pool expansion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrowPlan {
    pub level: Level,
    /// Members after the expansion, existing first.
    pub member_count: usize,
    pub before: Capacity,
    pub after: Capacity,
    pub added: Vec<Device>,
}

impl GrowPlan {
    /// Bytes the operator gains. Reported so the UI can state the outcome
    /// before a reshape that can run for hours starts.
    pub fn gained(&self) -> u64 {
        self.after.usable.saturating_sub(self.before.usable)
    }

    pub fn to_json(&self) -> Value {
        json!({
            "level": self.level.as_str(),
            "member_count": self.member_count,
            "before": self.before.to_json(),
            "after": self.after.to_json(),
            "gained_bytes": self.gained(),
            "devices": self.added.iter().map(|d| d.name.clone()).collect::<Vec<_>>(),
        })
    }
}

/// Validate adding devices to an existing pool as a capacity expansion.
///
/// A degraded array is refused: reshaping while redundancy is already spent
/// means a second failure during the reshape loses everything, and the reshape
/// is the longest window of risk the array will ever see.
///
/// An expansion that gains nothing is also refused. Adding a small disk to a
/// raid5 of larger disks is legal for mdadm but drops usable capacity per
/// member to the new minimum, so the operator would spend hours of reshape to
/// end up with less. Reporting that as an error is more honest than doing it.
pub fn plan_grow(
    level: &str,
    pool_state: &str,
    existing_sizes: &[u64],
    requested: &[String],
    inventory: &[Device],
) -> Result<GrowPlan, &'static str> {
    let level = Level::parse(level).ok_or(ERR_UNKNOWN_LEVEL)?;
    if !can_grow(level) {
        return Err(ERR_GROW_UNSUPPORTED);
    }
    if pool_state != "active" {
        return Err(ERR_GROW_DEGRADED);
    }
    if requested.is_empty() {
        return Err(ERR_TOO_FEW);
    }

    let mut seen = std::collections::BTreeSet::new();
    for device in requested {
        if !seen.insert(device.as_str()) {
            return Err(ERR_DUPLICATE);
        }
    }

    let mut added = Vec::with_capacity(requested.len());
    for wanted in requested {
        let found = inventory.iter().find(|d| &d.name == wanted).ok_or(ERR_UNKNOWN_DEVICE)?;
        if found.system {
            return Err(ERR_SYSTEM_DEVICE);
        }
        if found.pool_id.is_some() {
            return Err(ERR_ALREADY_CLAIMED);
        }
        if found.in_use {
            return Err(ERR_DEVICE_IN_USE);
        }
        if found.size_bytes == 0 {
            return Err(ERR_ZERO_SIZE);
        }
        added.push(found.clone());
    }

    if existing_sizes.len() < level.min_devices() || existing_sizes.contains(&0) {
        return Err(ERR_EXISTING_LAYOUT);
    }
    let before = capacity(level, existing_sizes)?;
    let mut sizes = existing_sizes.to_vec();
    sizes.extend(added.iter().map(|d| d.size_bytes));
    if level.requires_even_members() && sizes.len() % 2 != 0 {
        return Err(ERR_ODD_MEMBERS);
    }
    let after = capacity(level, &sizes)?;
    if after.usable <= before.usable {
        return Err(ERR_GROW_NO_GAIN);
    }

    Ok(GrowPlan { level, member_count: sizes.len(), before, after, added })
}

/// How urgently an operator has to act on a pool, derived from what is actually
/// wrong with it rather than from a single state string.
///
/// A degraded array and a degraded array with no spare left are very different
/// situations: the first heals by itself, the second is one disk away from total
/// loss. Collapsing both into "degraded" is what makes people ignore the warning
/// until it is too late.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    /// Every data member is present and no dead disk is still installed.
    Healthy,
    /// A member is missing and a spare is standing by, so a rebuild starts
    /// without anyone doing anything.
    RebuildableFromSpare,
    /// Redundancy is reduced and only a physical disk swap restores it.
    NeedsDisk,
    /// The array itself is gone. Nothing can be rebuilt from inside the product.
    Lost,
}

impl Health {
    pub fn as_str(self) -> &'static str {
        match self {
            Health::Healthy => "healthy",
            Health::RebuildableFromSpare => "rebuildable",
            Health::NeedsDisk => "needs-disk",
            Health::Lost => "lost",
        }
    }

    /// True when an operator has to physically do something. This is the flag
    /// that decides whether a notification is worth waking someone up for.
    pub fn needs_operator(self) -> bool {
        matches!(self, Health::NeedsDisk | Health::Lost)
    }
}

/// Whether an operator has to act, given the classification and whatever the
/// kernel says it is currently doing.
///
/// A rebuild in flight is work in progress, not a disk waiting to be swapped.
/// This matters most for a brand new parity array: mdadm reports it degraded for
/// the whole initial resync, and without this every pool anyone creates fires a
/// false alarm. Measured on a 3-disk raid5: state stayed degraded for roughly a
/// minute after create, which was long enough to queue an alert.
pub fn needs_operator_now(health: Health, rebuild: Option<&str>) -> bool {
    if rebuild.is_some() {
        return false;
    }
    health.needs_operator()
}
/// Classify a pool from its recorded state and member roles.
///
/// The counts come from the database rather than being recomputed here, so the
/// classification stays a pure function of what the product actually believes.
pub fn classify_health(state: &str, failed: usize, spares: usize) -> Health {
    match state {
        "failed" => Health::Lost,
        "degraded" => {
            if spares > 0 {
                Health::RebuildableFromSpare
            } else {
                Health::NeedsDisk
            }
        }
        _ => {
            // An array can report itself active while a member is still marked
            // failed: mdadm counts the replacement, not the corpse. The pool is
            // carrying data safely, but the dead disk is still installed and has
            // to be pulled, so this is not healthy either.
            if failed > 0 { Health::NeedsDisk } else { Health::Healthy }
        }
    }
}

/// Validate assigning a device as a hot spare.
///
/// A spare only helps a level that can rebuild onto it. Attaching one to raid0
/// or linear would consume a disk while changing nothing about survivability,
/// so it is refused with a distinct code the UI can explain.
pub fn plan_spare(level: &str, device: &str, inventory: &[Device]) -> Result<Device, &'static str> {
    let level = Level::parse(level).ok_or(ERR_UNKNOWN_LEVEL)?;
    if level.fault_tolerance(level.min_devices()) == 0 {
        return Err(ERR_SPARE_NOT_REDUNDANT);
    }
    let found = inventory.iter().find(|d| d.name == device).ok_or(ERR_UNKNOWN_DEVICE)?;
    if found.system {
        return Err(ERR_SYSTEM_DEVICE);
    }
    if found.pool_id.is_some() {
        return Err(ERR_ALREADY_CLAIMED);
    }
    if found.in_use {
        return Err(ERR_DEVICE_IN_USE);
    }
    if found.size_bytes == 0 {
        return Err(ERR_ZERO_SIZE);
    }
    Ok(found.clone())
}
/// Suggest a level for a device count, mirroring how SHR defaults behave:
/// prefer redundancy, then prefer keeping the most capacity.
pub fn suggest_level(device_count: usize) -> Option<Level> {
    match device_count {
        0 | 1 => None,
        2 => Some(Level::Raid1),
        3 | 4 => Some(Level::Raid5),
        _ => Some(Level::Raid6),
    }
}

/// Where inside the data root a pool may be attached.
///
/// Pools become real storage only when they are mounted under the data root, so
/// the attach path is validated here rather than trusted from a request. Anything
/// outside the teams tree is refused: the home and shared trees are managed by
/// the server itself, and letting an operator mount an array over them would hide
/// existing files rather than move them.
pub const ATTACH_PREFIX: &str = "teams/";

pub const ERR_ATTACH_PATH: &str = "storage-pool-attach-path-rejected";
pub const ERR_ATTACH_OCCUPIED: &str = "storage-pool-attach-occupied";
pub const ERR_NOT_ACTIVE: &str = "storage-pool-not-active";
pub const ERR_ATTACH_IN_USE: &str = "storage-pool-attach-in-use";
/// A pool row can say visible while the mount is unreachable from this
/// process, so placement checks the directory and reports this instead.
pub const ERR_ATTACH_NOT_VISIBLE: &str = "storage-pool-attach-not-visible";

/// Validate a requested attach path, returning the normalized relative path.
///
/// The returned value is joined onto the data root, so it must not escape it and
/// must not contain a component that a later join could reinterpret.
pub fn attach_path(candidate: &str) -> Result<String, &'static str> {
    let trimmed = candidate.trim().trim_start_matches('/');
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(ERR_ATTACH_PATH);
    }
    if !trimmed.starts_with(ATTACH_PREFIX) {
        return Err(ERR_ATTACH_PATH);
    }
    let name = &trimmed[ATTACH_PREFIX.len()..];
    // Exactly one component under the teams tree. Nested paths would let an
    // attach hide a subtree of an existing team folder.
    if name.is_empty() || name.contains('/') {
        return Err(ERR_ATTACH_PATH);
    }
    // The component becomes a directory name and a mount target, so keep it to
    // the same conservative set as pool names plus the uuid form team folders use.
    let ok = name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !ok || name.starts_with('-') || name.starts_with('.') {
        return Err(ERR_ATTACH_PATH);
    }
    if name == "." || name == ".." {
        return Err(ERR_ATTACH_PATH);
    }
    Ok(format!("{ATTACH_PREFIX}{name}"))
}

/// Attach lifecycle states, in the order a promotion moves through them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attach {
    /// Pool exists but holds no served data.
    Detached,
    /// The host agent has been asked to mount it.
    Attaching,
    /// Mounted and visible to the running API containers.
    Visible,
    /// Mounted on the host, but the containers cannot see it yet.
    ///
    /// The data root is bind-mounted with rprivate propagation, so a mount made
    /// after a container started does not appear inside it. This state exists so
    /// the UI can say "restart required" instead of pretending the pool is live.
    AwaitingRestart,
    Failed,
}

impl Attach {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "detached" => Some(Attach::Detached),
            "attaching" => Some(Attach::Attaching),
            "visible" => Some(Attach::Visible),
            "awaiting-restart" => Some(Attach::AwaitingRestart),
            "failed" => Some(Attach::Failed),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn as_str(self) -> &'static str {
        match self {
            Attach::Detached => "detached",
            Attach::Attaching => "attaching",
            Attach::Visible => "visible",
            Attach::AwaitingRestart => "awaiting-restart",
            Attach::Failed => "failed",
        }
    }

    /// True when data placed on this pool is actually reachable by the API.
    pub fn serves_data(self) -> bool {
        matches!(self, Attach::Visible)
    }

    /// True when an operator action (container restart) is required.
    pub fn needs_restart(self) -> bool {
        matches!(self, Attach::AwaitingRestart)
    }
}

/// Decide whether a pool may be attached right now.
///
/// A degraded array is allowed: refusing would mean an operator could not promote
/// a pool that is mid-rebuild but otherwise fine, and the redundancy warning is
/// already surfaced elsewhere. A pool that was never built, or one already
/// attached, is refused.
pub fn can_attach(pool_state: &str, attach_state: &str) -> Result<(), &'static str> {
    if !matches!(pool_state, "active" | "degraded") {
        return Err(ERR_NOT_ACTIVE);
    }
    match Attach::parse(attach_state) {
        Some(Attach::Detached) | Some(Attach::Failed) => Ok(()),
        _ => Err(ERR_ATTACH_OCCUPIED),
    }
}

/// Decide whether a pool may be detached.
///
/// Team folders placed on the pool must be moved or removed first, otherwise
/// detaching would make their files vanish from the API while the rows remain.
pub fn can_detach(attach_state: &str, dependent_folders: usize) -> Result<(), &'static str> {
    if dependent_folders > 0 {
        return Err(ERR_ATTACH_IN_USE);
    }
    match Attach::parse(attach_state) {
        Some(Attach::Detached) => Err(ERR_ATTACH_OCCUPIED),
        Some(_) => Ok(()),
        None => Err(ERR_ATTACH_OCCUPIED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(name: &str, gib: u64) -> Device {
        Device { name: name.into(), size_bytes: gib * 1024 * 1024 * 1024, in_use: false, system: false, pool_id: None }
    }

    fn names(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| (*v).to_owned()).collect()
    }

    const GIB: u64 = 1024 * 1024 * 1024;

    #[test]
    fn the_host_agent_allows_exactly_the_declared_operations() {
        // The agent enforces its own allowlist because it must not trust the
        // database it reads from. That makes the two lists a coupling: an
        // operation the API can queue but the agent refuses would sit pending
        // forever with no error the UI could show.
        //
        // Read at runtime rather than with include_str!: the test container only
        // mounts the rust crate, so a compile-time include makes the whole suite
        // unbuildable there. When the file is absent the check reports that it
        // could not verify instead of passing silently.
        let candidates = ["../scripts/storage_pool_agent.py", "scripts/storage_pool_agent.py"];
        let Some(source) = candidates.iter().find_map(|p| std::fs::read_to_string(p).ok()) else {
            eprintln!("agent source not reachable from this working directory; coupling not verified here");
            return;
        };
        let line = source
            .lines()
            .find(|l| l.starts_with("ALLOWED_OPERATIONS"))
            .expect("agent must declare ALLOWED_OPERATIONS");
        let inside = line
            .split_once('{')
            .and_then(|(_, rest)| rest.split_once('}'))
            .map(|(v, _)| v)
            .expect("ALLOWED_OPERATIONS must be a set literal");
        let agent: std::collections::BTreeSet<String> = inside
            .split(',')
            .map(|part| part.trim().trim_matches('"').to_owned())
            .filter(|part| !part.is_empty())
            .collect();
        let declared: std::collections::BTreeSet<String> = POOL_OPERATIONS.iter().map(|op| (*op).to_owned()).collect();
        assert_eq!(agent, declared, "agent allowlist and POOL_OPERATIONS disagree");
    }

    #[test]
    fn grow_reports_the_filesystem_as_pending_not_done() {
        // mdadm --grow returns once the reshape is queued, so the block device is
        // still growing. Production evidence: resize2fs run inline exited 0 with
        // "Nothing to do" and the filesystem stayed at 985.5M while the array had
        // reached 1604321280 bytes. The intent was already succeeded, so nothing
        // retried it.
        //
        // The agent must therefore never claim the filesystem is grown from inside
        // op_grow. This asserts the source does not do that, because the behaviour
        // lives in a host script the Rust suite cannot execute.
        let candidates = ["../scripts/storage_pool_agent.py", "scripts/storage_pool_agent.py"];
        let Some(source) = candidates.iter().find_map(|p| std::fs::read_to_string(p).ok()) else {
            eprintln!("agent source not reachable; deferred-resize contract not verified here");
            return;
        };
        let start = source.find("def op_grow(").expect("agent must define op_grow");
        let rest = &source[start..];
        let end = rest[1..].find("\ndef ").map(|i| i + 1).unwrap_or(rest.len());
        let body = &rest[..end];
        assert!(
            !body.contains("grow_filesystem("),
            "op_grow must not extend the filesystem inline; the reshape is still running"
        );
        assert!(body.contains("pending-reshape"), "op_grow must report the filesystem as pending");
        // And the self-correcting pass has to exist and run in the main loop,
        // otherwise the deferral would simply drop the work.
        assert!(source.contains("def pending_filesystem_growth("), "a deferred pass must exist to finish the growth");
        assert!(
            source.contains("drifted += pending_filesystem_growth(conn)"),
            "the deferred pass must be wired into the agent loop"
        );
    }
    #[test]
    fn a_healing_pool_mixes_disks_of_any_size() {
        let usable = |sizes: &[u64]| {
            let all = capacity(Level::Healing, sizes).unwrap();
            assert_eq!(all.usable + all.redundancy + all.wasted, all.raw);
            all.usable
        };
        assert_eq!(usable(&[4, 4]), 4);
        assert_eq!(usable(&[4, 4, 8]), 8, "a mirror of the same disks holds 4");
        assert_eq!(usable(&[2, 8]), 2, "the rest of the large disk has no partner");
        assert_eq!(usable(&[4, 4, 4]), 6);
        assert_eq!(Level::Healing.stored(), ("btrfs", "raid1"));
        assert_eq!(Level::parse(Level::Healing.as_str()), Some(Level::Healing));
    }
    #[test]
    fn the_operation_sql_list_quotes_every_entry() {
        let sql = operation_sql_list();
        for op in POOL_OPERATIONS {
            assert!(sql.contains(&format!("'{op}'")), "{op} missing from {sql}");
        }
        assert_eq!(sql.matches('\'').count(), POOL_OPERATIONS.len() * 2);
        assert!(is_pool_operation("grow"));
        assert!(!is_pool_operation("rm-rf"));
    }
    #[test]
    fn growing_a_raid5_reports_the_capacity_it_gains() {
        // Three 100 GiB members give 200 GiB usable; a fourth makes it 300.
        let inventory = vec![dev("/dev/sdd", 100)];
        let plan = plan_grow("raid5", "active", &[100 * GIB, 100 * GIB, 100 * GIB], &names(&["/dev/sdd"]), &inventory)
            .unwrap();
        assert_eq!(plan.member_count, 4);
        assert_eq!(plan.before.usable, 200 * GIB);
        assert_eq!(plan.after.usable, 300 * GIB);
        assert_eq!(plan.gained(), 100 * GIB);
    }

    #[test]
    fn growing_with_a_smaller_disk_is_refused_because_it_loses_capacity() {
        // mdadm resizes a parity array from its smallest member. Adding a 10 GiB
        // disk to a raid5 of 100 GiB disks is legal but drops usable capacity
        // from 200 GiB to 30 GiB, so hours of reshape would end in less space.
        let inventory = vec![dev("/dev/sdd", 10)];
        let err = plan_grow("raid5", "active", &[100 * GIB, 100 * GIB, 100 * GIB], &names(&["/dev/sdd"]), &inventory)
            .unwrap_err();
        assert_eq!(err, ERR_GROW_NO_GAIN);
    }

    #[test]
    fn mixed_raid0_uses_remaining_stripe_zones_and_capacity_overflow_is_rejected() {
        let mixed = capacity(Level::Raid0, &[1_000_000_000, 4_000_000_000]).unwrap();
        assert_eq!(mixed.usable, 5_000_000_000);
        assert_eq!(mixed.wasted, 0);
        assert_eq!(mixed.redundancy, 0);
        assert_eq!(mixed.to_json()["measured"], false);
        for level in [Level::Raid0, Level::Raid1, Level::Raid5, Level::Raid6, Level::Raid10, Level::Linear] {
            assert_eq!(capacity(level, &[u64::MAX, 1]), Err(ERR_CAPACITY_OVERFLOW));
        }
        let support = support_matrix();
        let engine = |name: &str| {
            support["engines"].as_array().unwrap().iter().find(|engine| engine["engine"] == name).unwrap().clone()
        };
        assert_eq!(engine("zfs")["implemented"], false);
        assert_eq!(engine("mdadm")["shr_allocator"], false);
    }

    #[test]
    fn growing_a_degraded_pool_is_refused() {
        // A reshape is the longest window where a second failure is fatal, and a
        // degraded array has already spent its redundancy.
        let inventory = vec![dev("/dev/sdd", 100)];
        let err = plan_grow("raid5", "degraded", &[100 * GIB, 100 * GIB, 100 * GIB], &names(&["/dev/sdd"]), &inventory)
            .unwrap_err();
        assert_eq!(err, ERR_GROW_DEGRADED);
    }

    #[test]
    fn raid0_and_raid10_cannot_be_grown() {
        assert!(!can_grow(Level::Raid0));
        assert!(!can_grow(Level::Raid10));
        assert!(can_grow(Level::Raid1));
        assert!(can_grow(Level::Raid5));
        assert!(can_grow(Level::Raid6));
        assert!(can_grow(Level::Linear));
        let inventory = vec![dev("/dev/sdd", 100)];
        let err = plan_grow("raid0", "active", &[100 * GIB, 100 * GIB], &names(&["/dev/sdd"]), &inventory).unwrap_err();
        assert_eq!(err, ERR_GROW_UNSUPPORTED);
    }

    #[test]
    fn growing_a_mirror_adds_a_copy_not_capacity() {
        // raid1 usable stays at the smallest member no matter how many copies
        // exist, so a mirror expansion never gains bytes and is refused here.
        // Redundancy is raised through add-spare instead.
        let inventory = vec![dev("/dev/sdc", 100)];
        let err = plan_grow("raid1", "active", &[100 * GIB, 100 * GIB], &names(&["/dev/sdc"]), &inventory).unwrap_err();
        assert_eq!(err, ERR_GROW_NO_GAIN);
    }

    #[test]
    fn growing_rejects_devices_the_host_is_using() {
        let mut busy = dev("/dev/sdd", 100);
        busy.system = true;
        assert_eq!(
            plan_grow("raid5", "active", &[100 * GIB, 100 * GIB, 100 * GIB], &names(&["/dev/sdd"]), &[busy])
                .unwrap_err(),
            ERR_SYSTEM_DEVICE
        );
        let mut claimed = dev("/dev/sde", 100);
        claimed.pool_id = Some("other".into());
        assert_eq!(
            plan_grow("raid5", "active", &[100 * GIB, 100 * GIB, 100 * GIB], &names(&["/dev/sde"]), &[claimed])
                .unwrap_err(),
            ERR_ALREADY_CLAIMED
        );
        assert_eq!(
            plan_grow("raid5", "active", &[100 * GIB, 100 * GIB, 100 * GIB], &names(&["/dev/sdz"]), &[]).unwrap_err(),
            ERR_UNKNOWN_DEVICE
        );
    }

    #[test]
    fn a_spare_only_makes_sense_on_a_redundant_level() {
        let inventory = vec![dev("/dev/sdd", 100)];
        assert!(plan_spare("raid5", "/dev/sdd", &inventory).is_ok());
        assert!(plan_spare("raid1", "/dev/sdd", &inventory).is_ok());
        assert!(plan_spare("raid6", "/dev/sdd", &inventory).is_ok());
        // raid0 and linear cannot rebuild, so a spare would idle forever.
        assert_eq!(plan_spare("raid0", "/dev/sdd", &inventory).unwrap_err(), ERR_SPARE_NOT_REDUNDANT);
        assert_eq!(plan_spare("linear", "/dev/sdd", &inventory).unwrap_err(), ERR_SPARE_NOT_REDUNDANT);
    }

    #[test]
    fn growing_preserves_the_capacity_accounting_identity() {
        // Whatever the reshape produces, the four figures must still add up, or
        // the UI would show capacity that does not exist.
        let inventory = vec![dev("/dev/sdd", 200)];
        let plan = plan_grow("raid6", "active", &[100 * GIB; 4], &names(&["/dev/sdd"]), &inventory).unwrap();
        let after = plan.after;
        assert_eq!(after.usable + after.redundancy + after.wasted, after.raw);
        // The 200 GiB disk contributes only 100 GiB; the rest is reported wasted.
        assert_eq!(after.wasted, 100 * GIB);
        assert_eq!(after.usable, 300 * GIB);
    }
    #[test]
    fn raid5_usable_capacity_excludes_one_member() {
        let c = capacity(Level::Raid5, &[100, 100, 100]).unwrap();
        assert_eq!(c.usable, 200);
        assert_eq!(c.raw, 300);
        assert_eq!(c.redundancy, 100);
        assert_eq!(c.wasted, 0);
    }

    #[test]
    fn mixed_sizes_report_wasted_bytes() {
        // 1 TB + 1 TB + 4 TB in raid5: mdadm uses 1 TB per member, so 3 TB of
        // the large disk is unreachable. Operators must see this before commit.
        let c = capacity(Level::Raid5, &[1000, 1000, 4000]).unwrap();
        assert_eq!(c.usable, 2000);
        assert_eq!(c.wasted, 3000);
        assert_eq!(c.redundancy, 1000);
        assert_eq!(c.usable + c.redundancy + c.wasted, c.raw);
    }

    #[test]
    fn linear_uses_every_byte() {
        let c = capacity(Level::Linear, &[1000, 2000, 3000]).unwrap();
        assert_eq!(c.usable, 6000);
        assert_eq!(c.wasted, 0);
        assert_eq!(c.redundancy, 0);
    }

    #[test]
    fn raid1_keeps_only_smallest_member() {
        // 500 + 1000: mdadm mirrors 500, so each member spends 500. That leaves
        // 500 for the mirror copy (redundancy) and 500 stranded on the larger
        // disk (wasted). The three buckets must always reconstruct the raw total.
        let c = capacity(Level::Raid1, &[500, 1000]).unwrap();
        assert_eq!(c.usable, 500);
        assert_eq!(c.redundancy, 500);
        assert_eq!(c.wasted, 500);
        assert_eq!(c.usable + c.redundancy + c.wasted, c.raw);
    }

    #[test]
    fn three_way_mirror_spends_two_members_on_redundancy() {
        let c = capacity(Level::Raid1, &[100, 100, 100]).unwrap();
        assert_eq!(c.usable, 100);
        assert_eq!(c.redundancy, 200);
        assert_eq!(c.wasted, 0);
    }

    #[test]
    fn every_level_conserves_raw_bytes() {
        // Guards the accounting itself: no level may invent or lose capacity.
        let sets: [&[u64]; 4] = [&[100, 100], &[100, 200, 300], &[500, 500, 500, 500], &[1, 2, 3, 4, 5, 6]];
        for level in [Level::Raid0, Level::Raid1, Level::Raid5, Level::Raid6, Level::Raid10, Level::Linear] {
            for sizes in sets {
                if sizes.len() < level.min_devices() {
                    continue;
                }
                if level.requires_even_members() && sizes.len() % 2 != 0 {
                    continue;
                }
                let c = capacity(level, sizes).unwrap();
                assert_eq!(
                    c.usable + c.redundancy + c.wasted,
                    c.raw,
                    "level {} sizes {:?} did not conserve bytes",
                    level.as_str(),
                    sizes
                );
                assert!(c.usable <= c.raw, "usable exceeded raw for {}", level.as_str());
            }
        }
    }

    #[test]
    fn raid10_halves_member_count() {
        let c = capacity(Level::Raid10, &[100, 100, 100, 100]).unwrap();
        assert_eq!(c.usable, 200);
        assert_eq!(c.redundancy, 200);
    }

    #[test]
    fn raid6_reserves_two_members() {
        let c = capacity(Level::Raid6, &[100, 100, 100, 100]).unwrap();
        assert_eq!(c.usable, 200);
        assert_eq!(c.redundancy, 200);
    }

    #[test]
    fn capacity_of_empty_set_is_zero() {
        let c = capacity(Level::Raid5, &[]).unwrap();
        assert_eq!(c.usable, 0);
        assert_eq!(c.raw, 0);
    }

    #[test]
    fn system_device_is_rejected_even_when_requested_first() {
        let mut root = dev("/dev/sda1", 200);
        root.system = true;
        root.in_use = true;
        let inv = vec![root, dev("/dev/loop20", 10), dev("/dev/loop21", 10)];
        let err = plan_create("tank", "raid1", &names(&["/dev/sda1", "/dev/loop20"]), &inv).unwrap_err();
        assert_eq!(err, ERR_SYSTEM_DEVICE);
    }

    #[test]
    fn parent_disk_of_root_is_rejected_even_when_not_itself_mounted() {
        // /dev/sda carries the root partition but is not mounted itself, so the
        // in_use flag is false. Only the system flag catches it. Handing this
        // disk to mdadm would destroy the running host, which is why the guard
        // exists independently of in_use.
        let mut parent = dev("/dev/sda", 200);
        parent.system = true;
        parent.in_use = false;
        let inv = vec![parent, dev("/dev/loop20", 10)];
        let err = plan_create("tank", "raid1", &names(&["/dev/sda", "/dev/loop20"]), &inv).unwrap_err();
        assert_eq!(err, ERR_SYSTEM_DEVICE);
    }

    #[test]
    fn mounted_device_is_rejected() {
        let mut busy = dev("/dev/loop20", 10);
        busy.in_use = true;
        let inv = vec![busy, dev("/dev/loop21", 10)];
        let err = plan_create("tank", "raid1", &names(&["/dev/loop20", "/dev/loop21"]), &inv).unwrap_err();
        assert_eq!(err, ERR_DEVICE_IN_USE);
    }

    #[test]
    fn device_claimed_by_another_pool_is_rejected() {
        let mut claimed = dev("/dev/loop20", 10);
        claimed.pool_id = Some("pool-a".into());
        let inv = vec![claimed, dev("/dev/loop21", 10)];
        let err = plan_create("tank", "raid1", &names(&["/dev/loop20", "/dev/loop21"]), &inv).unwrap_err();
        assert_eq!(err, ERR_ALREADY_CLAIMED);
    }

    #[test]
    fn device_absent_from_inventory_is_rejected() {
        let inv = vec![dev("/dev/loop20", 10), dev("/dev/loop21", 10)];
        let err = plan_create("tank", "raid1", &names(&["/dev/loop20", "/dev/sdz9"]), &inv).unwrap_err();
        assert_eq!(err, ERR_UNKNOWN_DEVICE);
    }

    #[test]
    fn duplicate_device_is_rejected_before_inventory_lookup() {
        // Passing the same disk twice would let mdadm build a mirror with one
        // real device. The duplicate check must run even when the name is valid.
        let inv = vec![dev("/dev/loop20", 10)];
        let err = plan_create("tank", "raid1", &names(&["/dev/loop20", "/dev/loop20"]), &inv).unwrap_err();
        assert_eq!(err, ERR_DUPLICATE);
    }

    #[test]
    fn raid5_with_two_devices_is_rejected() {
        let inv = vec![dev("/dev/loop20", 10), dev("/dev/loop21", 10)];
        let err = plan_create("tank", "raid5", &names(&["/dev/loop20", "/dev/loop21"]), &inv).unwrap_err();
        assert_eq!(err, ERR_TOO_FEW);
    }

    #[test]
    fn raid10_rejects_odd_member_count() {
        let inv = vec![
            dev("/dev/loop20", 10),
            dev("/dev/loop21", 10),
            dev("/dev/loop22", 10),
            dev("/dev/loop23", 10),
            dev("/dev/loop24", 10),
        ];
        let requested = names(&["/dev/loop20", "/dev/loop21", "/dev/loop22", "/dev/loop23", "/dev/loop24"]);
        let err = plan_create("tank", "raid10", &requested, &inv).unwrap_err();
        assert_eq!(err, ERR_ODD_MEMBERS);
    }

    #[test]
    fn zero_size_device_is_rejected() {
        let inv = vec![dev("/dev/loop20", 0), dev("/dev/loop21", 10)];
        let err = plan_create("tank", "raid1", &names(&["/dev/loop20", "/dev/loop21"]), &inv).unwrap_err();
        assert_eq!(err, ERR_ZERO_SIZE);
    }

    #[test]
    fn valid_plan_reports_capacity_and_members() {
        let inv = vec![dev("/dev/loop20", 10), dev("/dev/loop21", 10), dev("/dev/loop22", 10)];
        let requested = names(&["/dev/loop20", "/dev/loop21", "/dev/loop22"]);
        let plan = plan_create("tank", "raid5", &requested, &inv).unwrap();
        assert_eq!(plan.level, Level::Raid5);
        assert_eq!(plan.members.len(), 3);
        assert_eq!(plan.capacity.usable, 20 * 1024 * 1024 * 1024);
    }

    #[test]
    fn pool_names_reject_shell_and_path_characters() {
        assert!(valid_name("tank"));
        assert!(valid_name("tank-1"));
        assert!(valid_name("pool_2"));
        assert!(!valid_name(""));
        assert!(!valid_name("-tank"));
        assert!(!valid_name("Tank"));
        assert!(!valid_name("tank/../etc"));
        assert!(!valid_name("tank;rm"));
        assert!(!valid_name("tank pool"));
        assert!(!valid_name(&"t".repeat(33)));
    }

    #[test]
    fn unknown_level_is_rejected() {
        let inv = vec![dev("/dev/loop20", 10), dev("/dev/loop21", 10)];
        let err = plan_create("tank", "raidz", &names(&["/dev/loop20", "/dev/loop21"]), &inv).unwrap_err();
        assert_eq!(err, ERR_UNKNOWN_LEVEL);
    }

    #[test]
    fn fault_tolerance_matches_level_semantics() {
        assert_eq!(Level::Raid0.fault_tolerance(4), 0);
        assert_eq!(Level::Linear.fault_tolerance(4), 0);
        assert_eq!(Level::Raid1.fault_tolerance(2), 1);
        assert_eq!(Level::Raid1.fault_tolerance(3), 2);
        assert_eq!(Level::Raid5.fault_tolerance(6), 1);
        assert_eq!(Level::Raid6.fault_tolerance(6), 2);
        assert_eq!(Level::Raid10.fault_tolerance(4), 1);
    }

    #[test]
    fn suggested_level_prefers_redundancy() {
        assert_eq!(suggest_level(1), None);
        assert_eq!(suggest_level(2), Some(Level::Raid1));
        assert_eq!(suggest_level(3), Some(Level::Raid5));
        assert_eq!(suggest_level(4), Some(Level::Raid5));
        assert_eq!(suggest_level(6), Some(Level::Raid6));
    }

    #[test]
    fn attach_path_requires_the_teams_prefix() {
        assert_eq!(attach_path("teams/tank").unwrap(), "teams/tank");
        assert_eq!(attach_path("/teams/tank").unwrap(), "teams/tank");
        assert_eq!(attach_path("  teams/tank  ").unwrap(), "teams/tank");
        // The home and shared trees are server-managed; mounting over them would
        // hide existing files instead of moving them.
        assert_eq!(attach_path("homes/abc").unwrap_err(), ERR_ATTACH_PATH);
        assert_eq!(attach_path("shared").unwrap_err(), ERR_ATTACH_PATH);
        assert_eq!(attach_path("").unwrap_err(), ERR_ATTACH_PATH);
        assert_eq!(attach_path("teams/").unwrap_err(), ERR_ATTACH_PATH);
    }

    #[test]
    fn attach_path_refuses_traversal_and_nesting() {
        // A nested path could hide a subtree of an existing team folder.
        assert_eq!(attach_path("teams/a/b").unwrap_err(), ERR_ATTACH_PATH);
        assert_eq!(attach_path("teams/../etc").unwrap_err(), ERR_ATTACH_PATH);
        assert_eq!(attach_path("teams/..").unwrap_err(), ERR_ATTACH_PATH);
        assert_eq!(attach_path("teams/.hidden").unwrap_err(), ERR_ATTACH_PATH);
        assert_eq!(attach_path("teams/-lead").unwrap_err(), ERR_ATTACH_PATH);
        assert_eq!(attach_path("teams/Tank").unwrap_err(), ERR_ATTACH_PATH);
        assert_eq!(attach_path("teams/a b").unwrap_err(), ERR_ATTACH_PATH);
        assert_eq!(attach_path("teams/a;rm").unwrap_err(), ERR_ATTACH_PATH);
        let long = format!("teams/{}", "a".repeat(200));
        assert_eq!(attach_path(&long).unwrap_err(), ERR_ATTACH_PATH);
    }

    #[test]
    fn attach_accepts_uuid_style_names() {
        // Team folders use uuids as their storage component, so a promotion that
        // reuses that shape has to be accepted.
        let uuid = "4fdbfe19-79e9-44a4-b742-9cdc423ad910";
        let wanted = format!("teams/{uuid}");
        assert_eq!(attach_path(&wanted).unwrap(), wanted);
    }

    #[test]
    fn only_a_built_array_can_be_attached() {
        assert!(can_attach("active", "detached").is_ok());
        // Mid-rebuild is still promotable; redundancy is warned about separately.
        assert!(can_attach("degraded", "detached").is_ok());
        // A retry after a failed attach must be possible.
        assert!(can_attach("active", "failed").is_ok());
        assert_eq!(can_attach("creating", "detached").unwrap_err(), ERR_NOT_ACTIVE);
        assert_eq!(can_attach("planned", "detached").unwrap_err(), ERR_NOT_ACTIVE);
        assert_eq!(can_attach("failed", "detached").unwrap_err(), ERR_NOT_ACTIVE);
        assert_eq!(can_attach("removed", "detached").unwrap_err(), ERR_NOT_ACTIVE);
    }

    #[test]
    fn an_already_attached_pool_is_not_attached_twice() {
        assert_eq!(can_attach("active", "visible").unwrap_err(), ERR_ATTACH_OCCUPIED);
        assert_eq!(can_attach("active", "attaching").unwrap_err(), ERR_ATTACH_OCCUPIED);
        assert_eq!(can_attach("active", "awaiting-restart").unwrap_err(), ERR_ATTACH_OCCUPIED);
        assert_eq!(can_attach("active", "nonsense").unwrap_err(), ERR_ATTACH_OCCUPIED);
    }

    #[test]
    fn detach_refuses_while_team_folders_live_on_the_pool() {
        // Detaching with folders still placed would make their files disappear
        // from the API while the database rows survive.
        assert_eq!(can_detach("visible", 1).unwrap_err(), ERR_ATTACH_IN_USE);
        assert_eq!(can_detach("awaiting-restart", 3).unwrap_err(), ERR_ATTACH_IN_USE);
        assert!(can_detach("visible", 0).is_ok());
        assert!(can_detach("awaiting-restart", 0).is_ok());
        // Nothing to detach.
        assert_eq!(can_detach("detached", 0).unwrap_err(), ERR_ATTACH_OCCUPIED);
    }

    #[test]
    fn only_visible_attachment_serves_data() {
        assert!(Attach::Visible.serves_data());
        // This is the whole point of the extra state: a host mount the containers
        // cannot see must not count as serving data.
        assert!(!Attach::AwaitingRestart.serves_data());
        assert!(Attach::AwaitingRestart.needs_restart());
        assert!(!Attach::Detached.serves_data());
        assert!(!Attach::Attaching.serves_data());
        assert!(!Attach::Failed.serves_data());
        assert!(!Attach::Visible.needs_restart());
    }

    #[test]
    fn attach_states_round_trip() {
        for state in ["detached", "attaching", "visible", "awaiting-restart", "failed"] {
            assert_eq!(Attach::parse(state).unwrap().as_str(), state);
        }
        assert!(Attach::parse("mounted").is_none());
    }

    /// Read the host agent source, or report that the coupling could not be
    /// checked from this working directory rather than passing silently.
    fn agent_source() -> Option<String> {
        ["../scripts/storage_pool_agent.py", "scripts/storage_pool_agent.py"]
            .iter()
            .find_map(|p| std::fs::read_to_string(p).ok())
    }

    #[test]
    fn a_hot_spare_is_not_recorded_as_an_active_member() {
        // A spare recorded as active is counted as usable capacity by plan_grow,
        // which reads role=active members to compute the current layout, and it
        // makes the UI claim a standby disk is carrying data. mdadm parks the disk
        // as a spare, so the row has to say spare.
        let Some(source) = agent_source() else {
            eprintln!("agent source not reachable; spare-role contract not verified here");
            return;
        };
        let start = source.find("elif operation == \"add-spare\" and pool_id:").expect("agent must apply add-spare");
        let rest = &source[start..];
        let end = rest.find("\n    elif operation ==").map(|i| i + 1).unwrap_or(rest.len());
        // Look only at the values actually handed to SQL. Scanning the whole
        // block would match the word in a comment, which is how the first
        // version of this test failed on correct code.
        let values: Vec<&str> = rest[..end]
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .filter(|line| line.contains("payload.get"))
            .collect();
        assert!(!values.is_empty(), "could not find the add-spare parameter tuple");
        let joined = values.join("\n");
        assert!(joined.contains("\"spare\""), "add-spare must record the spare role, got: {joined}");
        assert!(!joined.contains("\"active\""), "add-spare must not record the member as active, got: {joined}");
    }
    #[test]
    fn member_roles_are_reconciled_against_the_kernel() {
        // mdadm decides whether an added disk parks as a spare or is pulled
        // straight into a rebuild, and a rebuild finishes minutes after the
        // intent already reported success. Without a reconcile pass the row
        // keeps saying "spare" for a disk that is now carrying data.
        let Some(source) = agent_source() else {
            eprintln!("agent source not reachable; role reconcile contract not verified here");
            return;
        };
        assert!(source.contains("def sync_member_roles("), "agent must reconcile member roles");
        assert!(source.contains("def member_roles("), "agent must read roles from mdstat");
        // The reconcile has to actually run in the periodic cycle, not just exist.
        let start = source.find("def main(").expect("agent must define main");
        assert!(
            source[start..].contains("sync_member_roles(conn)"),
            "sync_member_roles must be called from the periodic cycle"
        );
        // (S) is how mdstat marks a spare and (F) a failed member; parsing only
        // one of them would silently mislabel the other.
        let start = source.find("def member_roles(").expect("member_roles must exist");
        let rest = &source[start..];
        let end = rest[1..].find("\ndef ").map(|i| i + 1).unwrap_or(rest.len());
        let body = &rest[..end];
        assert!(body.contains("(S)"), "must recognise the spare marker");
        assert!(body.contains("(F)"), "must recognise the failed marker");
    }
    #[test]
    fn the_snapshot_reports_operator_need_through_the_shared_rule() {
        // needs_operator_now is only useful if the snapshot actually calls it. An
        // earlier version inlined the check in control.rs, so the unit tests could
        // not see it: deleting the suppression left every test passing while newly
        // created pools fired false alarms in production.
        let candidates = ["src/control.rs", "../rust/src/control.rs"];
        let Some(source) = candidates.iter().find_map(|p| std::fs::read_to_string(p).ok()) else {
            eprintln!("control.rs not reachable; snapshot coupling not verified here");
            return;
        };
        assert!(
            source.contains("needs_operator_now("),
            "the storage snapshot must derive needs_operator from the shared rule"
        );
        // And it must not re-derive it from the classification alone, which would
        // reintroduce the false alarm on a resyncing array.
        let quote = '"';
        let forbidden = format!("needs_operator{}:health.needs_operator()", quote);
        assert!(!source.contains(&forbidden), "the snapshot must not bypass the rebuild suppression");
    }
    #[test]
    fn a_rebuilding_array_is_not_recorded_as_degraded() {
        // Measured on this host: creating a 3-disk raid5 wrote state=active, then
        // the same agent cycle read "[3/2] recovery=20%" from mdstat and wrote the
        // pool back to degraded. It returned to active one cycle later, which was
        // long enough to queue a needs-disk alert on three healthy disks.
        //
        // A rebuild in progress is not a missing disk. The agent must leave the
        // recorded state alone while the kernel reports progress, and the rebuild
        // field in the snapshot carries the reduced-redundancy fact instead.
        let Some(source) = agent_source() else {
            eprintln!("agent source not reachable; rebuild-state contract not verified here");
            return;
        };
        let start = source.find("def sync_pool_states(").expect("agent must sync pool states");
        let rest = &source[start..];
        let end = rest[1..].find("\ndef ").map(|i| i + 1).unwrap_or(rest.len());
        let body = &rest[..end];
        assert!(body.contains("rebuilding"), "sync_pool_states must notice an in-flight rebuild");
        assert!(
            body.contains("recovery") && body.contains("resync"),
            "both the initial resync and a recovery must count as in-flight"
        );
        // The guard has to short-circuit before the state is written, otherwise
        // noticing the rebuild changes nothing.
        let guard = body.find("rebuilding.get(device)").expect("must gate on the rebuild flag for this array");
        let write = body.find("wanted = ").expect("must compute the wanted state");
        assert!(guard < write, "the rebuild guard must run before the state is recomputed");
    }
}
