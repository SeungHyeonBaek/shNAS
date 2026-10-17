//! Each irreversible boundary gets its own reviewed action. A long copy may
//! outlive its initial approval, but it cannot use that expired approval to
//! freeze a source or publish a different namespace location.

use super::*;

#[path = "namespace_move_engine.rs"]
mod engine;
#[cfg(test)]
#[path = "namespace_move_integration_tests.rs"]
mod integration_tests;
#[cfg(test)]
#[path = "namespace_move_tests.rs"]
pub(super) mod tests;
#[cfg(test)]
pub(crate) fn test_api_fixture() -> (tempfile::TempDir, Config, auth::SessionUser) {
    let value = tests::fixture();
    (value._temp, value.config, value.user)
}

const JOB_LEASE: i64 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Operation {
    Copy,
    Quiesce,
    Commit,
    Activate,
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    v: u8,
    scope: String,
    operation: Operation,
    target_id: Option<String>,
    move_id: Option<String>,
}
impl Request {
    fn validate(&self) -> Result<()> {
        if self.v != 1 || self.scope.is_empty() || self.scope.len() > 256 {
            bail!("namespace-move-request-invalid");
        }
        if let Some(id) = &self.move_id {
            checked_id(id)?;
        }
        if self
            .target_id
            .as_deref()
            .is_some_and(|value| !safe_id(value))
        {
            bail!("namespace-move-target-invalid");
        }
        let new_copy =
            self.operation == Operation::Copy && self.target_id.is_some() && self.move_id.is_none();
        if !new_copy && (self.target_id.is_some() || self.move_id.is_none()) {
            bail!("namespace-move-request-options-invalid");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Prepared {
    v: u8,
    domain: String,
    request: Request,
    namespace: String,
    user_id: String,
    move_id: String,
    source_generation: i64,
    source_relative: String,
    target_relative: String,
    binding: MoveBinding,
    policy_sha256: String,
    phase: String,
    manifest_sha256: Option<String>,
    verification_mac: Option<String>,
    issued: i64,
    expires: i64,
}
impl Prepared {
    fn target(&self) -> Result<String> {
        Ok(hex::encode(security::sha256(&serde_json::to_vec(self)?)))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    v: u8,
    namespace: String,
    prepared: Prepared,
    approval: security_stepup::QueuedBinding,
}

struct Observation {
    binding: MoveBinding,
    sha256: String,
    source_relative: String,
    target_relative: String,
    source: Option<TargetIdentity>,
    target: Option<TargetIdentity>,
    preflight: Value,
    state: String,
    reason: String,
    observed: i64,
}
fn observation(conn: &Connection, namespace: &str, target_id: &str) -> Result<Observation> {
    let row=conn.query_row("SELECT contract_json,policy_sha256,source_relative,target_relative,source_identity_json,target_identity_json,preflight_json,state,reason,observed,policy_generation FROM namespace_move_targets WHERE namespace=? AND target_id=?",params![namespace,target_id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?,r.get::<_,String>(8)?,r.get::<_,i64>(9)?,r.get::<_,i64>(10)?))).optional()?.context("namespace-move-target-unconfigured")?;
    let (
        contract,
        sha256,
        source_relative,
        target_relative,
        source,
        target,
        preflight,
        state,
        reason,
        observed,
        generation,
    ) = row;
    if contract.len() > 32 * 1024
        || source.len() > 16 * 1024
        || target.len() > 16 * 1024
        || preflight.len() > 64 * 1024
        || !valid_digest(&sha256)
    {
        bail!("namespace-move-observation-invalid");
    }
    let binding: MoveBinding =
        serde_json::from_str(&contract).context("namespace-move-observation-invalid")?;
    if binding.namespace != namespace
        || binding.target_id != target_id
        || binding.generation != generation
    {
        bail!("namespace-move-observation-invalid");
    }
    checked_relative(&source_relative)?;
    checked_relative(&target_relative)?;
    let source = if source == "{}" {
        None
    } else {
        Some(
            serde_json::from_str::<TargetIdentity>(&source)
                .context("namespace-move-observation-invalid")?,
        )
    };
    let target = if target == "{}" {
        None
    } else {
        Some(
            serde_json::from_str::<TargetIdentity>(&target)
                .context("namespace-move-observation-invalid")?,
        )
    };
    if source
        .as_ref()
        .is_some_and(|value| !binding.source.matches(value))
        || target
            .as_ref()
            .is_some_and(|value| !binding.target.matches(value))
    {
        bail!("namespace-move-observation-invalid");
    }
    Ok(Observation {
        binding,
        sha256,
        source_relative,
        target_relative,
        source,
        target,
        preflight: serde_json::from_str(&preflight)?,
        state,
        reason,
        observed,
    })
}
fn fresh_observation(value: &Observation) -> Result<()> {
    let now = auth::now();
    if value.observed > now || value.observed < now - OBSERVATION_TTL {
        bail!("namespace-move-observation-stale");
    }
    Ok(())
}

#[derive(Clone)]
struct Move {
    id: String,
    namespace: String,
    scope: String,
    source_generation: i64,
    target_generation: i64,
    source_relative: String,
    target_relative: String,
    source: TargetIdentity,
    target: TargetIdentity,
    binding: MoveBinding,
    policy_sha256: String,
    phase: String,
    source_frozen: bool,
    guard: Option<Value>,
    manifest_sha256: Option<String>,
    verification_mac: Option<String>,
    files: u64,
    bytes: u64,
    copied_bytes: u64,
    retained_until: i64,
    last_error: String,
    created: i64,
    updated: i64,
    committed: Option<i64>,
    job_id: Option<String>,
    job_state: Option<String>,
}
fn move_record(conn: &Connection, id: &str) -> Result<Move> {
    checked_id(id)?;
    let value=conn.query_row("SELECT namespace,scope,source_generation,target_generation,source_relative,target_relative,source_identity_json,target_identity_json,contract_json,policy_sha256,phase,source_frozen,kernel_guard_json,manifest_sha256,verification_mac,manifest_files,manifest_bytes,copied_bytes,retained_until,last_error,created,updated,committed,job_id,(SELECT state FROM core_jobs WHERE id=namespace_moves.job_id) FROM namespace_moves WHERE id=?",params![id],|r|{
        Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?,r.get::<_,String>(8)?,r.get::<_,String>(9)?,r.get::<_,String>(10)?,r.get::<_,bool>(11)?,r.get::<_,Option<String>>(12)?,r.get::<_,Option<String>>(13)?,r.get::<_,Option<String>>(14)?,r.get::<_,i64>(15)?,r.get::<_,i64>(16)?,r.get::<_,i64>(17)?,r.get::<_,i64>(18)?,r.get::<_,String>(19)?,r.get::<_,i64>(20)?,r.get::<_,i64>(21)?,r.get::<_,Option<i64>>(22)?,r.get::<_,Option<String>>(23)?,r.get::<_,Option<String>>(24)?))
    }).optional()?.context("namespace-move-not-found")?;
    let (
        namespace,
        scope,
        source_generation,
        target_generation,
        source_relative,
        target_relative,
        source,
        target,
        binding,
        policy_sha256,
        phase,
        source_frozen,
        guard,
        manifest_sha256,
        verification_mac,
        files,
        bytes,
        copied_bytes,
        retained_until,
        last_error,
        created,
        updated,
        committed,
        job_id,
        job_state,
    ) = value;
    if binding.len() > 32 * 1024
        || source.len() > 16 * 1024
        || target.len() > 16 * 1024
        || guard.as_ref().is_some_and(|s| s.len() > 16 * 1024)
        || source_generation < 0
        || source_generation.checked_add(1) != Some(target_generation)
        || !valid_digest(&policy_sha256)
        || manifest_sha256.as_deref().is_some_and(|v| !valid_digest(v))
        || verification_mac
            .as_deref()
            .is_some_and(|v| !valid_digest(v))
    {
        bail!("namespace-move-record-invalid");
    }
    let files = u64::try_from(files).context("namespace-move-record-invalid")?;
    let bytes = u64::try_from(bytes).context("namespace-move-record-invalid")?;
    let copied_bytes = u64::try_from(copied_bytes).context("namespace-move-record-invalid")?;
    checked_relative(&source_relative)?;
    checked_relative(&target_relative)?;
    let binding: MoveBinding = serde_json::from_str(&binding)?;
    let source: TargetIdentity = serde_json::from_str(&source)?;
    let target: TargetIdentity = serde_json::from_str(&target)?;
    if binding.namespace != namespace
        || !binding.source.matches(&source)
        || !binding.target.matches(&target)
    {
        bail!("namespace-move-record-invalid");
    }
    Ok(Move {
        id: id.into(),
        namespace,
        scope,
        source_generation,
        target_generation,
        source_relative,
        target_relative,
        source,
        target,
        binding,
        policy_sha256,
        phase,
        source_frozen,
        guard: guard.map(|s| serde_json::from_str(&s)).transpose()?,
        manifest_sha256,
        verification_mac,
        files,
        bytes,
        copied_bytes,
        retained_until,
        last_error,
        created,
        updated,
        committed,
        job_id,
        job_state,
    })
}

fn require_admin(conn: &Connection, user: &auth::SessionUser) -> Result<()> {
    security_stepup::active_version(conn, user)?;
    let current:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE id=? AND role='admin' AND state='active' AND guest=0 AND must_change_password=0)",params![user.id],|r|r.get(0))?;
    if user.role != "admin" || !current {
        bail!("namespace-move-admin-required");
    }
    Ok(())
}
fn scope_namespace(
    conn: &Connection,
    config: &Config,
    user: &auth::SessionUser,
    scope: &str,
) -> Result<String> {
    require_admin(conn, user)?;
    // Recovery of this move must remain accessible to a current administrator
    // while its own write barrier or activation fence is installed.
    auth::scope_root_authorized(conn, config, user, scope, true)?;
    let namespace = crate::content_identity::namespace(&user.id, scope);
    if !namespace_valid(&namespace) {
        bail!("namespace-move-namespace-invalid");
    }
    Ok(namespace)
}
fn no_pending_writes(conn: &Connection, namespace: &str) -> Result<()> {
    let pending:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM upload_sessions WHERE state IN ('created','uploading') AND (CASE WHEN scope='home' THEN 'home:'||owner_id ELSE scope END)=?) OR EXISTS(SELECT 1 FROM upload_publications WHERE state='prepared' AND (CASE WHEN scope='home' THEN 'home:'||owner_id ELSE scope END)=?) OR EXISTS(SELECT 1 FROM mutation_journal WHERE state='prepared' AND (CASE WHEN scope='home' THEN 'home:'||actor_id ELSE scope END)=?) OR EXISTS(SELECT 1 FROM sync_replacements WHERE namespace=? AND state IN ('prepared','exchanged','preserved','blocked'))",params![namespace,namespace,namespace,namespace],|r|r.get(0))?;
    if pending {
        bail!("namespace-move-pending-writer-recovery-required");
    }
    Ok(())
}
fn phase_allowed(operation: Operation, phase: &str) -> bool {
    match operation {
        Operation::Copy => matches!(phase, "planned" | "copying" | "copied"),
        Operation::Quiesce => matches!(
            phase,
            "copied" | "quiescing" | "frozen" | "verifying" | "verified"
        ),
        Operation::Commit => phase == "verified",
        Operation::Activate => phase == "committing",
        Operation::Cancel => matches!(
            phase,
            "planned"
                | "copying"
                | "copied"
                | "quiescing"
                | "frozen"
                | "verifying"
                | "verified"
                | "failed"
        ),
    }
}
fn source_generation(conn: &Connection, config: &Config, namespace: &str) -> Result<i64> {
    match location(conn, config, namespace)? {
        None => Ok(0),
        Some(value) if value.state == "active" => Ok(value.generation),
        Some(_) => bail!("namespace-move-activating"),
    }
}
fn record_matches_prepared(row: &Move, value: &Prepared) -> Result<()> {
    if row.id != value.move_id
        || row.namespace != value.namespace
        || row.source_generation != value.source_generation
        || row.source_relative != value.source_relative
        || row.target_relative != value.target_relative
        || row.binding != value.binding
        || row.policy_sha256 != value.policy_sha256
        || row.phase != value.phase
        || row.manifest_sha256 != value.manifest_sha256
        || row.verification_mac != value.verification_mac
    {
        bail!("namespace-move-reviewed-state-changed");
    }
    Ok(())
}
fn assert_location_phase(conn: &Connection, config: &Config, value: &Prepared) -> Result<()> {
    if value.request.operation == Operation::Activate {
        let mapped =
            location(conn, config, &value.namespace)?.context("namespace-move-location-missing")?;
        if mapped.state != "activating"
            || mapped.move_id != value.move_id
            || mapped.generation != value.source_generation + 1
            || mapped.relative_root != value.target_relative
        {
            bail!("namespace-move-location-generation-changed");
        }
    } else {
        let mapped = location(conn, config, &value.namespace)?;
        let (generation, relative) = if let Some(mapped) = mapped {
            if mapped.state != "active" {
                bail!("namespace-move-activating");
            }
            (mapped.generation, mapped.relative_root)
        } else {
            (
                0,
                relative_root(config, &default_root(conn, config, &value.namespace)?)?,
            )
        };
        if generation != value.source_generation || relative != value.source_relative {
            bail!("namespace-move-location-generation-changed");
        }
    }
    Ok(())
}

pub fn prepare(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    let request: Request =
        serde_json::from_value(body.clone()).context("namespace-move-request-invalid")?;
    request.validate()?;
    let conn = db::open_readonly(&config.db)?;
    let namespace = scope_namespace(&conn, config, user, &request.scope)?;
    if namespace == "shared" {
        bail!("namespace-move-smb-remap-unimplemented");
    }
    let now = auth::now();
    let prepared = if let Some(id) = &request.move_id {
        let row = move_record(&conn, id)?;
        if row.namespace != namespace || !phase_allowed(request.operation, &row.phase) {
            bail!("namespace-move-phase-invalid");
        }
        if row.job_id.as_deref().is_some_and(|id|conn.query_row("SELECT EXISTS(SELECT 1 FROM core_jobs WHERE id=? AND state IN ('queued','running'))",params![id],|r|r.get::<_,bool>(0)).unwrap_or(true)){bail!("namespace-move-job-busy");}
        // A retained move can be reviewed after a restart even when its old
        // empty-target preflight has expired. The host independently reads
        // the protected policy and live native identities before execution.
        let observed = observation(&conn, &namespace, &row.binding.target_id)?;
        if observed.sha256 != row.policy_sha256 || observed.binding != row.binding {
            bail!("namespace-move-policy-changed");
        }
        Prepared {
            v: 1,
            domain: "namespace-move".into(),
            request,
            namespace,
            user_id: user.id.clone(),
            move_id: row.id,
            source_generation: row.source_generation,
            source_relative: row.source_relative,
            target_relative: row.target_relative,
            binding: row.binding,
            policy_sha256: row.policy_sha256,
            phase: row.phase,
            manifest_sha256: row.manifest_sha256,
            verification_mac: row.verification_mac,
            issued: now,
            expires: now + REVIEW_TTL,
        }
    } else {
        let observed = observation(
            &conn,
            &namespace,
            request
                .target_id
                .as_deref()
                .context("namespace-move-target-required")?,
        )?;
        fresh_observation(&observed)?;
        if observed.state != "ready" || observed.source.is_none() || observed.target.is_none() {
            bail!("namespace-move-target-unavailable");
        }
        no_pending_writes(&conn, &namespace)?;
        let generation = source_generation(&conn, config, &namespace)?;
        if observed.preflight["source_generation"].as_i64() != Some(generation) {
            bail!("namespace-move-observation-stale");
        }
        Prepared {
            v: 1,
            domain: "namespace-move".into(),
            request,
            namespace,
            user_id: user.id.clone(),
            move_id: uuid::Uuid::new_v4().to_string(),
            source_generation: generation,
            source_relative: observed.source_relative,
            target_relative: observed.target_relative,
            binding: observed.binding,
            policy_sha256: observed.sha256,
            phase: "planned".into(),
            manifest_sha256: None,
            verification_mac: None,
            issued: now,
            expires: now + REVIEW_TTL,
        }
    };
    assert_location_phase(&conn, config, &prepared)?;
    Ok(
        json!({"v":1,"purpose":"native-storage","target":prepared.target()?,"prepared":prepared,"contract":{"phases":["copy","quiesce","commit"],"new_approval_at_each_boundary":true,"source_deleted":false,"automatic_retry":false,"retained_source":"read-only after commit","smb_remap_implemented":false,"space_reserved":false}}),
    )
}

fn validate_prepared(
    conn: &Connection,
    config: &Config,
    user: &auth::SessionUser,
    value: &Prepared,
) -> Result<Option<Move>> {
    value.request.validate()?;
    checked_id(&value.move_id)?;
    let now = auth::now();
    if value.v != 1
        || value.domain != "namespace-move"
        || value.user_id != user.id
        || value.namespace == "shared"
        || value.issued > now
        || value.expires <= now
        || value.expires <= value.issued
        || value.expires > value.issued + REVIEW_TTL
        || value.source_generation < 0
        || value.source_generation == i64::MAX
        || !valid_digest(&value.policy_sha256)
        || scope_namespace(conn, config, user, &value.request.scope)? != value.namespace
    {
        bail!("namespace-move-review-expired-or-invalid");
    }
    let observed = observation(conn, &value.namespace, &value.binding.target_id)?;
    if observed.sha256 != value.policy_sha256
        || observed.binding != value.binding
        || observed.source_relative != value.source_relative
        || observed.target_relative != value.target_relative
    {
        bail!("namespace-move-policy-changed");
    }
    assert_location_phase(conn, config, value)?;
    if let Some(id) = &value.request.move_id {
        if id != &value.move_id {
            bail!("namespace-move-review-invalid");
        }
        let row = move_record(conn, id)?;
        record_matches_prepared(&row, value)?;
        if !phase_allowed(value.request.operation, &row.phase) {
            bail!("namespace-move-phase-invalid");
        }
        if row.job_id.as_deref().is_some_and(|id|conn.query_row("SELECT EXISTS(SELECT 1 FROM core_jobs WHERE id=? AND state IN ('queued','running'))",params![id],|r|r.get::<_,bool>(0)).unwrap_or(true)){bail!("namespace-move-job-busy");}
        Ok(Some(row))
    } else {
        fresh_observation(&observed)?;
        if value.request.operation != Operation::Copy
            || value.request.target_id.as_deref() != Some(value.binding.target_id.as_str())
            || value.phase != "planned"
            || value.manifest_sha256.is_some()
            || value.verification_mac.is_some()
            || observed.state != "ready"
            || observed.source.is_none()
            || observed.target.is_none()
            || observed.preflight["source_generation"].as_i64() != Some(value.source_generation)
        {
            bail!("namespace-move-target-unavailable");
        }
        no_pending_writes(conn, &value.namespace)?;
        if conn.query_row("SELECT EXISTS(SELECT 1 FROM namespace_moves WHERE namespace=? AND phase NOT IN ('committed','cancelled'))",params![value.namespace],|r|r.get::<_,bool>(0))?{bail!("namespace-move-already-active");}
        Ok(None)
    }
}

pub fn enqueue(
    config: &Config,
    user: &auth::SessionUser,
    body: &Value,
    token: &str,
) -> Result<Value> {
    crate::lifecycle::require_writable(config)?;
    let value: Prepared =
        serde_json::from_value(body.clone()).context("namespace-move-review-invalid")?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous = validate_prepared(&tx, config, user, &value)?;
    let queued: i64 = tx.query_row(
        "SELECT count(*) FROM core_jobs WHERE kind=? AND state IN ('queued','running')",
        params![KIND],
        |r| r.get(0),
    )?;
    if queued >= 64 {
        bail!("namespace-move-queue-full");
    }
    let target = value.target()?;
    let approval =
        security_stepup::consume_queued(&tx, config, user, "native-storage", &target, token)?;
    let id = security::random_token(20);
    let now = auth::now();
    let payload = Payload {
        v: 1,
        namespace: value.namespace.clone(),
        prepared: value.clone(),
        approval,
    };
    tx.execute("INSERT INTO core_jobs(id,kind,dedupe_key,submitter_id,payload,state,max_attempts,created,updated) VALUES(?,?,?,?,?,'queued',1,?,?)",params![id,KIND,target,user.id,serde_json::to_string(&payload)?,now,now])?;
    if previous.is_none() {
        let observed = observation(&tx, &value.namespace, &value.binding.target_id)?;
        tx.execute("INSERT INTO namespace_moves(id,namespace,scope,submitter_id,source_generation,target_generation,source_relative,target_relative,source_identity_json,target_identity_json,policy_sha256,contract_json,prepared_json,phase,retained_until,created,updated,job_id) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,'planned',?,?,?,?)",params![value.move_id,value.namespace,value.request.scope,user.id,value.source_generation,value.source_generation+1,value.source_relative,value.target_relative,serde_json::to_string(&observed.source.context("namespace-move-observation-invalid")?)?,serde_json::to_string(&observed.target.context("namespace-move-observation-invalid")?)?,value.policy_sha256,serde_json::to_string(&value.binding)?,serde_json::to_string(&value)?,now+value.binding.retention_seconds,now,now,id])?;
    } else {
        let changed=tx.execute("UPDATE namespace_moves SET prepared_json=?,job_id=?,lease_owner=NULL,lease_until=NULL,last_error='',updated=? WHERE id=? AND phase=? AND lease_generation<9223372036854775807",params![serde_json::to_string(&value)?,id,now,value.move_id,value.phase])?;
        if changed != 1 {
            bail!("namespace-move-fence-exhausted-or-changed");
        }
    }
    tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'storage.move.queued',?,?,?)",params![user.id,value.namespace,json!({"job_id":id,"move_id":value.move_id,"operation":value.request.operation,"target":target,"source_generation":value.source_generation}).to_string(),now])?;
    tx.commit()?;
    jobs::wake(config);
    crate::perf::job_enqueued();
    Ok(
        json!({"v":1,"job_id":id,"move_id":value.move_id,"namespace":value.namespace,"operation":value.request.operation,"state":"queued","automatic_retry":false}),
    )
}

fn move_status(value: &Move) -> Value {
    json!({"id":value.id,"namespace":value.namespace,"scope":value.scope,"target_id":value.binding.target_id,"phase":value.phase,"source_generation":value.source_generation,"target_generation":value.target_generation,"source_relative":value.source_relative,"target_relative":value.target_relative,"source_frozen":value.source_frozen,"kernel_guard":value.guard,"manifest_sha256":value.manifest_sha256,"files":value.files,"bytes":value.bytes,"copied_bytes":value.copied_bytes,"retained_until":value.retained_until,"source_deleted":false,"created":value.created,"updated":value.updated,"committed":value.committed,"last_error":value.last_error,"job_id":value.job_id,"job_state":value.job_state,"automatic_retry":false})
}
pub fn status(config: &Config, user: &auth::SessionUser, scope: &str) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    let namespace = scope_namespace(&conn, config, user, scope)?;
    let ids=conn.prepare("SELECT target_id FROM namespace_move_targets WHERE namespace=? ORDER BY target_id LIMIT 256")?.query_map(params![namespace],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut targets = Vec::new();
    for id in ids {
        let value = observation(&conn, &namespace, &id)?;
        let fresh = fresh_observation(&value).is_ok();
        targets.push(json!({"target_id":id,"state":if fresh{&value.state}else{"unavailable"},"reason":if fresh{value.reason.as_str()}else{"namespace-move-observation-stale"},"observed":value.observed,"source_relative":value.source_relative,"target_relative":value.target_relative,"preflight":value.preflight}));
    }
    let ids = conn
        .prepare(
            "SELECT id FROM namespace_moves WHERE namespace=? ORDER BY created DESC,id LIMIT 100",
        )?
        .query_map(params![namespace], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut moves = Vec::new();
    for id in ids {
        moves.push(move_status(&move_record(&conn, &id)?));
    }
    let mapped = location(&conn, config, &namespace)?;
    Ok(
        json!({"v":1,"namespace":namespace,"targets":targets,"moves":moves,"location":mapped.map(|v|json!({"generation":v.generation,"relative_root":v.relative_root,"state":v.state,"move_id":v.move_id})),"smb_remap_implemented":false,"source_automatic_deletion":false}),
    )
}
pub fn job_status(config: &Config, user: &auth::SessionUser, id: &str) -> Result<Value> {
    if id.is_empty() || id.len() > 128 {
        bail!("namespace-move-job-not-found");
    }
    let conn = db::open_readonly(&config.db)?;
    require_admin(&conn, user)?;
    let(job_id,payload,state,result,error)=conn.query_row("SELECT id,payload,state,result,last_error FROM core_jobs WHERE kind=? AND submitter_id=? AND (id=? OR dedupe_key=?) ORDER BY created DESC LIMIT 1",params![KIND,user.id,id,id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,Option<String>>(4)?))).optional()?.context("namespace-move-job-not-found")?;
    let payload: Payload = serde_json::from_str(&payload).context("namespace-move-job-invalid")?;
    if scope_namespace(&conn, config, user, &payload.prepared.request.scope)? != payload.namespace {
        bail!("namespace-move-job-not-found");
    }
    Ok(
        json!({"v":1,"job_id":job_id,"move_id":payload.prepared.move_id,"namespace":payload.namespace,"operation":payload.prepared.request.operation,"state":state,"result":result.map(|s|serde_json::from_str::<Value>(&s)).transpose()?,"error":error,"automatic_retry":false,"move":move_status(&move_record(&conn,&payload.prepared.move_id)?)}),
    )
}

pub async fn run_cli(args: Vec<String>) -> Result<()> {
    let action = args.first().map(String::as_str).unwrap_or("help");
    if args.len() != 1
        || !matches!(
            action,
            "validate-policy" | "observe" | "refresh-locations" | "work-once" | "worker"
        )
    {
        bail!("namespace-move-command: validate-policy | observe | refresh-locations | work-once | worker");
    }
    let config = Config::load()?;
    db::ensure_current_schema(&config)?;
    if unsafe { libc::geteuid() } != 0 {
        bail!("namespace-move-host-root-required");
    }
    if action == "validate-policy" {
        let value = load_policy(&config)?;
        println!(
            "{}",
            json!({"v":1,"valid":true,"policy_sha256":value.sha256,"bindings":value.policy.bindings.len(),"filesystem_verified":false})
        );
        return Ok(());
    }
    if action == "refresh-locations" {
        println!("{}", refresh_locations(&config)?);
        return Ok(());
    }
    if action == "observe" {
        let value = tokio::task::spawn_blocking(move || observe(&config)).await??;
        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }
    let owner = format!(
        "namespace-move-{}-{}",
        std::process::id(),
        security::random_token(8)
    );
    if action == "work-once" {
        engine::recover_expired(&config)?;
        println!(
            "{}",
            json!({"v":1,"worked":engine::run_one(&config,&owner).await?})
        );
        return Ok(());
    }
    let mut recovered = 0;
    loop {
        let mut wake = jobs::WakeListener::new(&config);
        // Full metadata preflight is an explicit `observe` operation. An idle
        // worker must not rescan every namespace tree on a periodic timer.
        if auth::now() - recovered >= 60 {
            engine::recover_expired(&config)?;
            recovered = auth::now();
        }
        if !engine::run_one(&config, &owner).await? {
            wake.wait(jobs::fallback_poll()).await;
        }
    }
}
