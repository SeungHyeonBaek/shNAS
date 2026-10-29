use super::*;
use crate::{catalog, mutations, security_stepup};
use rusqlite::{Connection, TransactionBehavior};

const OBSERVATION_TTL: i64 = 300;
const PREPARE_TTL: i64 = 300;
const JOB_LEASE: i64 = 7500;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    v: u8,
    namespace: String,
    prepared: Prepared,
    approval: security_stepup::QueuedBinding,
}

fn require_admin(conn: &Connection, user: &auth::SessionUser) -> Result<()> {
    security_stepup::active_version(conn, user)?;
    let allowed:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE id=? AND role='admin' AND state='active' AND guest=0 AND must_change_password=0)",params![user.id],|row|row.get(0))?;
    if !allowed || user.role != "admin" {
        bail!("storage-admin-required");
    }
    Ok(())
}
fn scope_namespace(config: &Config, user: &auth::SessionUser, scope: &str) -> Result<String> {
    auth::scope_root(config, user, scope)?;
    mutations::require_scope_write(config, user, scope)?;
    let namespace = catalog::namespace(user, scope);
    if !namespace_valid(&namespace) {
        bail!("storage-namespace-invalid");
    }
    Ok(namespace)
}
struct Observation {
    binding: PolicyBinding,
    sha256: String,
    identity: TargetIdentity,
    observed: i64,
    version: Option<String>,
}
fn observation(conn: &Connection, namespace: &str) -> Result<Observation> {
    let row=conn.query_row("SELECT contract,policy_sha256,identity,state,observed,backend_version,generation,host_path,backend FROM native_storage_bindings WHERE namespace=?",params![namespace],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?,row.get::<_,i64>(4)?,row.get::<_,Option<String>>(5)?,row.get::<_,i64>(6)?,row.get::<_,String>(7)?,row.get::<_,String>(8)?))).optional()?.context("storage-namespace-not-configured")?;
    let (contract, sha256, identity, state, observed, version, generation, host_path, backend) =
        row;
    if state != "configured" {
        bail!("storage-binding-unavailable");
    }
    let now = auth::now();
    if observed > now || observed < now - OBSERVATION_TTL {
        bail!("storage-binding-observation-stale");
    }
    let binding: PolicyBinding =
        serde_json::from_str(&contract).context("storage-binding-observation-invalid")?;
    let identity: TargetIdentity =
        serde_json::from_str(&identity).context("storage-binding-observation-invalid")?;
    validate_policy(&Policy {
        version: 1,
        bindings: vec![binding.clone()],
    })?;
    if binding.namespace != namespace
        || binding.generation != generation
        || binding.path != Path::new(&host_path)
        || serde_json::to_value(binding.backend)?.as_str() != Some(&backend)
        || identity.path != binding.path
        || identity.backend != binding.backend
        || identity.native_id != binding.native_id
        || identity.dataset != binding.dataset
        || sha256.len() != 64
        || !sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        bail!("storage-binding-observation-invalid");
    }
    Ok(Observation {
        binding,
        sha256,
        identity,
        observed,
        version,
    })
}
fn operation_allowed(binding: &PolicyBinding, request: &NativeRequest) -> Result<()> {
    if !binding.operations.contains(request.operation.name()) {
        bail!("storage-operation-not-allowed");
    }
    if request.operation == Operation::Resume && binding.backend != BackendKind::Zfs {
        bail!("storage-resume-not-supported");
    }
    if let Some(bytes) = request.quota_bytes {
        if binding
            .quota_ceiling_bytes
            .is_none_or(|maximum| bytes > maximum)
        {
            bail!("storage-quota-exceeds-policy");
        }
    }
    Ok(())
}
fn request_ownership(
    conn: &Connection,
    request: &NativeRequest,
    namespace: &str,
    user_id: &str,
) -> Result<()> {
    if let Some(id) = &request.snapshot_id {
        let allowed:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM native_snapshot_records WHERE id=? AND namespace=? AND owner_id=? AND state='ready')",params![id,namespace,user_id],|row|row.get(0))?;
        if !allowed {
            bail!("storage-snapshot-not-found");
        }
    }
    if let Some(id) = &request.stream_id {
        let allowed:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM native_storage_streams s JOIN native_snapshot_records n ON n.id=s.snapshot_id WHERE s.id=? AND s.namespace=? AND n.owner_id=? AND s.state='ready' AND n.state='ready')",params![id,namespace,user_id],|row|row.get(0))?;
        if !allowed {
            bail!("storage-stream-not-found");
        }
    }
    if let Some(id) = &request.receive_id {
        let allowed:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM native_storage_receives r JOIN native_storage_streams s ON s.id=r.stream_id JOIN native_snapshot_records n ON n.id=s.snapshot_id WHERE r.id=? AND r.namespace=? AND n.owner_id=? AND r.state='resumable' AND s.state='ready' AND n.state='ready')",params![id,namespace,user_id],|row|row.get(0))?;
        if !allowed {
            bail!("storage-receive-not-resumable");
        }
    }
    Ok(())
}
/// Build a reviewable, deterministic action target. Callers obtain a step-up
/// grant for `purpose=native-storage,target=<target>` before submitting it.
pub fn prepare(config: &Config, user: &auth::SessionUser, body: &Value) -> Result<Value> {
    let request: NativeRequest =
        serde_json::from_value(body.clone()).context("storage-request-invalid")?;
    request.validate()?;
    let conn = db::open_readonly(&config.db)?;
    require_admin(&conn, user)?;
    let namespace = scope_namespace(config, user, &request.scope)?;
    let observed = observation(&conn, &namespace)?;
    operation_allowed(&observed.binding, &request)?;
    request_ownership(&conn, &request, &namespace, &user.id)?;
    let issued = auth::now();
    let prepared = Prepared {
        v: 1,
        request,
        namespace,
        user_id: user.id.clone(),
        resource_id: uuid::Uuid::new_v4().to_string(),
        generation: observed.binding.generation,
        policy_sha256: observed.sha256,
        identity: observed.identity,
        issued,
        expires: issued + PREPARE_TTL,
    };
    Ok(
        json!({"v":1,"purpose":"native-storage","target":prepared.target()?,"prepared":prepared,"contract":{"consistency":"filesystem-only","application_recovery_point":false,"restore_mode":"new-private-clone","independent_backup":false,"automatic_retry":false}}),
    )
}
fn validate_prepared(
    conn: &Connection,
    config: &Config,
    user: &auth::SessionUser,
    prepared: &Prepared,
) -> Result<()> {
    prepared.request.validate()?;
    private_id(&prepared.resource_id)?;
    let now = auth::now();
    if prepared.v != 1
        || prepared.user_id != user.id
        || prepared.issued > now
        || prepared.expires <= now
        || prepared.expires <= prepared.issued
        || prepared.expires > prepared.issued.saturating_add(PREPARE_TTL)
        || prepared.namespace != scope_namespace(config, user, &prepared.request.scope)?
    {
        bail!("storage-prepared-request-expired-or-invalid");
    }
    require_admin(conn, user)?;
    let observed = observation(conn, &prepared.namespace)?;
    if observed.binding.generation != prepared.generation
        || observed.sha256 != prepared.policy_sha256
        || observed.identity != prepared.identity
    {
        bail!("storage-prepared-target-changed");
    }
    operation_allowed(&observed.binding, &prepared.request)?;
    request_ownership(conn, &prepared.request, &prepared.namespace, &user.id)?;
    Ok(())
}
pub fn enqueue(
    config: &Config,
    user: &auth::SessionUser,
    body: &Value,
    token: &str,
) -> Result<Value> {
    crate::lifecycle::require_writable(config)?;
    let prepared: Prepared =
        serde_json::from_value(body.clone()).context("storage-prepared-request-invalid")?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    validate_prepared(&tx, config, user, &prepared)?;
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM core_jobs WHERE kind=? AND state IN ('queued','running')",
        params![KIND],
        |row| row.get(0),
    )?;
    let own:i64=tx.query_row("SELECT count(*) FROM core_jobs WHERE kind=? AND submitter_id=? AND state IN ('queued','running')",params![KIND,user.id],|row|row.get(0))?;
    if count >= 256 || own >= 16 {
        bail!("storage-queue-capacity");
    }
    if prepared.request.operation == Operation::Snapshot {
        let snapshots:i64=tx.query_row("SELECT count(*) FROM native_snapshot_records WHERE namespace=? AND state IN ('queued','creating','ready')",params![prepared.namespace],|row|row.get(0))?;
        if snapshots >= 1000 {
            bail!("storage-snapshot-capacity");
        }
    }
    let target = prepared.target()?;
    let approval =
        security_stepup::consume_queued(&tx, config, user, "native-storage", &target, token)?;
    let payload = Payload {
        v: 1,
        namespace: prepared.namespace.clone(),
        prepared: prepared.clone(),
        approval,
    };
    let id = security::random_token(20);
    let now = auth::now();
    tx.execute("INSERT INTO core_jobs(id,kind,dedupe_key,submitter_id,payload,state,max_attempts,created,updated) VALUES(?,?,?,?,?,'queued',1,?,?)",params![id,KIND,target,user.id,serde_json::to_string(&payload)?,now,now])?;
    if prepared.request.operation == Operation::Snapshot {
        tx.execute("INSERT INTO native_snapshot_records(id,namespace,owner_id,scope,label,backend,source_identity,generation,policy_sha256,state,job_id,created,updated) VALUES(?,?,?,?,?,?,?,?,?,'queued',?,?,?)",params![prepared.resource_id,prepared.namespace,user.id,prepared.request.scope,prepared.request.label,serde_json::to_value(prepared.identity.backend)?.as_str(),serde_json::to_string(&prepared.identity)?,prepared.generation,prepared.policy_sha256,id,now,now])?;
    }
    tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'storage.native.queued',?,?,?)",params![user.id,prepared.namespace,json!({"job_id":id,"operation":prepared.request.operation,"target":target,"generation":prepared.generation}).to_string(),now])?;
    tx.commit()?;
    crate::perf::job_enqueued();
    jobs::wake(config);
    Ok(
        json!({"v":1,"job_id":id,"resource_id":prepared.resource_id,"namespace":prepared.namespace,"operation":prepared.request.operation,"state":"queued","automatic_retry":false}),
    )
}
pub fn job_status(config: &Config, user: &auth::SessionUser, id: &str) -> Result<Value> {
    if id.is_empty() || id.len() > 128 {
        bail!("storage-job-not-found");
    }
    let conn = db::open_readonly(&config.db)?;
    require_admin(&conn, user)?;
    let(job_id,state,result,error,created,updated,payload)=conn.query_row("SELECT id,state,result,last_error,created,updated,payload FROM core_jobs WHERE kind=? AND submitter_id=? AND (id=? OR dedupe_key=?) ORDER BY created DESC LIMIT 1",params![KIND,user.id,id,id],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,Option<String>>(2)?,row.get::<_,Option<String>>(3)?,row.get::<_,i64>(4)?,row.get::<_,i64>(5)?,row.get::<_,String>(6)?))).optional()?.context("storage-job-not-found")?;
    let payload: Payload = serde_json::from_str(&payload).context("storage-job-invalid")?;
    if scope_namespace(config, user, &payload.prepared.request.scope)? != payload.namespace {
        bail!("storage-job-not-found");
    }
    Ok(
        json!({"v":1,"job_id":job_id,"namespace":payload.namespace,"operation":payload.prepared.request.operation,"resource_id":payload.prepared.resource_id,"state":state,"result":result.and_then(|text|serde_json::from_str::<Value>(&text).ok()),"error":error,"created":created,"updated":updated,"automatic_retry":false,"inspect_after_interruption":state=="failed"}),
    )
}
pub fn list_snapshots(
    config: &Config,
    user: &auth::SessionUser,
    scope: Option<&str>,
) -> Result<Vec<Value>> {
    if user.guest || user.role != "admin" {
        return Ok(Vec::new());
    }
    let conn = db::open_readonly(&config.db)?;
    require_admin(&conn, user)?;
    if let Some(scope) = scope {
        scope_namespace(config, user, scope)?;
    }
    let mut statement=conn.prepare("SELECT id,namespace,scope,label,backend,state,job_id,manifest,created,updated FROM native_snapshot_records WHERE owner_id=? AND (? IS NULL OR scope=?) ORDER BY created DESC,id LIMIT 1000")?;
    let rows = statement
        .query_map(params![user.id, scope, scope], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, i64>(9)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut result = Vec::new();
    for (id, namespace, scope, label, backend, state, job_id, manifest, created, updated) in rows {
        if scope_namespace(config, user, &scope).ok().as_deref() != Some(&namespace) {
            continue;
        }
        let manifest = manifest.and_then(|value| serde_json::from_str::<Value>(&value).ok());
        result.push(json!({"id":id,"namespace":namespace,"scope":scope,"label":label,"backend":backend,"storage_mode":"native","native":true,"state":state,"job_id":job_id,"created":created,"updated":updated,"manifest":manifest,"files":null,"bytes":manifest.as_ref().and_then(|value|value["bytes"].as_u64()),"consistency":"filesystem-only","application_recovery_point":false,"restore_mode":"new-private-clone","independent_backup":false}));
    }
    Ok(result)
}
fn feature_operation(name: &str) -> Option<&'static str> {
    match name {
        "native_snapshot" => Some("snapshot"),
        "native_scrub" => Some("scrub"),
        "native_quota" => Some("quota"),
        "native_checksum" => Some("checksum"),
        _ => None,
    }
}
pub fn status(config: &Config, user: &auth::SessionUser, scope: &str) -> Result<Value> {
    let conn = db::open_readonly(&config.db)?;
    require_admin(&conn, user)?;
    let namespace = scope_namespace(config, user, scope)?;
    let raw = conn
        .query_row(
            "SELECT backend,state,reason,observed FROM native_storage_bindings WHERE namespace=?",
            params![namespace],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?;
    let filesystem = raw.as_ref().map(|row| row.0.as_str()).unwrap_or("other");
    let mut profile = super::super::profile_for_filesystem(filesystem);
    let current = observation(&conn, &namespace);
    let Some(observed) = current.as_ref().ok() else {
        let reason = current
            .err()
            .map(|error| error.to_string())
            .unwrap_or_else(|| "storage-namespace-not-configured".into());
        if let Some(features) = profile["features"].as_object_mut() {
            for feature in features.values_mut() {
                if feature["implemented"] == true {
                    feature["reason"] = json!(reason);
                }
            }
        }
        return Ok(
            json!({"v":1,"namespace":namespace,"profile":profile,"state":raw.as_ref().map(|row|row.1.as_str()).unwrap_or("unconfigured"),"reason":reason,"host_observed_at":raw.as_ref().map(|row|row.3),"application_recovery_point":false}),
        );
    };
    let mut successes = BTreeMap::new();
    let mut statement=conn.prepare("SELECT operation,success,detail,checked_at FROM native_storage_observations WHERE namespace=? AND generation=? AND policy_sha256=? AND identity=?")?;
    let rows = statement
        .query_map(
            params![
                namespace,
                observed.binding.generation,
                observed.sha256,
                serde_json::to_string(&observed.identity)?
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (operation, success, detail, checked) in rows {
        successes.insert(
            operation,
            (
                success,
                serde_json::from_str::<Value>(&detail).unwrap_or(Value::Null),
                checked,
            ),
        );
    }
    let mut legacy = BTreeMap::new();
    if let Some(features) = profile["features"].as_object_mut() {
        for (name, feature) in features {
            let operation = feature_operation(name);
            let configured = operation.is_some_and(|operation| {
                observed.binding.operations.contains(operation) || operation == "checksum"
            }) || (name == "send_receive"
                && observed.binding.operations.contains("send")
                && observed.binding.operations.contains("receive"));
            let latest = operation.and_then(|operation| successes.get(operation));
            let active = latest.is_some_and(|(success, _, _)| *success)
                || (name == "send_receive"
                    && ["send", "receive"].into_iter().all(|operation| {
                        successes
                            .get(operation)
                            .is_some_and(|(success, _, _)| *success)
                    }));
            let recent = latest.is_some_and(|(_, _, checked)| {
                *checked <= auth::now() && *checked >= auth::now() - 86400
            }) || (name == "send_receive"
                && ["send", "receive"].into_iter().all(|operation| {
                    successes.get(operation).is_some_and(|(_, _, checked)| {
                        *checked <= auth::now() && *checked >= auth::now() - 86400
                    })
                }));
            let verified = active
                && recent
                && (name != "native_quota"
                    || latest.is_some_and(|(_, detail, _)| detail["write_limit_tested"] == true));
            let implemented = feature["implemented"] == true;
            let available = implemented && configured && verified;
            feature["configured"] = json!(configured && implemented);
            feature["active"] = json!(active);
            feature["verified"] = json!(verified);
            feature["available"] = json!(available);
            feature["checked_at"] = json!(latest.map(|(_, _, checked)| *checked));
            feature["backend_version"] = json!(observed.version);
            feature["reason"] = json!(if !implemented {
                "adapter-not-implemented"
            } else if !configured {
                "operation-not-configured"
            } else if available {
                "native-operation-observed"
            } else if name == "native_quota" && active {
                "native-property-set-write-limit-not-tested"
            } else {
                "native-operation-not-verified"
            });
            legacy.insert(name.clone(), available);
        }
    }
    profile["capabilities"] = json!(legacy);
    Ok(
        json!({"v":1,"namespace":namespace,"profile":profile,"state":"configured","generation":observed.binding.generation,"identity":observed.identity,"host_observed_at":observed.observed,"allowed_operations":observed.binding.operations,"quota_ceiling_bytes":observed.binding.quota_ceiling_bytes,"operation_observations":successes,"application_recovery_point":false,"verification":"actual-command-postconditions; separate failure-injection and data-recovery fixture required"}),
    )
}
fn fresh_user(
    config: &Config,
    approval: &security_stepup::QueuedBinding,
) -> Result<auth::SessionUser> {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        "cookie",
        axum::http::HeaderValue::from_str(&format!("nas_session={}", approval.binding.session_id))
            .context("storage-approval-invalid")?,
    );
    let user = auth::authenticate(
        config,
        &headers,
        false,
        true,
        "/api/v2/admin/storage/native",
    )
    .map_err(|_| anyhow::anyhow!("storage-approval-session-invalid"))?;
    if user.id != approval.binding.user_id {
        bail!("storage-approval-user-mismatch");
    }
    Ok(user)
}
fn worker_authorize(
    config: &Config,
    job: &jobs::Job,
    owner: &str,
    payload: &Payload,
) -> Result<auth::SessionUser> {
    if payload.v != 1 || payload.namespace != payload.prepared.namespace {
        bail!("storage-job-invalid");
    }
    let user = fresh_user(config, &payload.approval)?;
    let conn = db::open_readonly(&config.db)?;
    security_stepup::check_queued(
        &conn,
        config,
        &payload.approval,
        "native-storage",
        &payload.prepared.target()?,
    )?;
    require_admin(&conn, &user)?;
    crate::lifecycle::require_writable(config)?;
    if user.id != payload.prepared.user_id
        || scope_namespace(config, &user, &payload.prepared.request.scope)? != payload.namespace
    {
        bail!("storage-approval-scope-changed");
    }
    payload.prepared.request.validate()?;
    private_id(&payload.prepared.resource_id)?;
    request_ownership(
        &conn,
        &payload.prepared.request,
        &payload.namespace,
        &user.id,
    )?;
    let claimed:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM core_jobs WHERE id=? AND kind=? AND submitter_id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>? AND max_attempts=1 AND attempts=1)",params![job.id,KIND,user.id,owner,job.fence,auth::now()],|row|row.get(0))?;
    if !claimed {
        bail!("storage-job-lease-lost");
    }
    // This runs after the namespace lock is acquired and before every native
    // command as well as before locking. A move may have published a new root
    // while this worker was waiting; current ACLs alone still authorize that
    // namespace, but they cannot authorize using its retained old source.
    let host_root = auth::scope_root(config, &user, &payload.prepared.request.scope)?;
    if fs::canonicalize(host_root)? != payload.prepared.identity.path {
        bail!("storage-host-namespace-path-mismatch");
    }
    Ok(user)
}
pub(super) fn binding_lock(binding: &PolicyBinding) -> Result<File> {
    private_directory(&binding.private_root)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(binding.private_root.join("worker.lock"))?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.uid() != 0
        || metadata.mode() & 0o077 != 0
    {
        bail!("storage-worker-lock-unsafe");
    }
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        bail!("storage-namespace-busy");
    }
    Ok(file)
}
fn execute_job(config: &Config, job: &jobs::Job, owner: &str) -> Result<Value> {
    let payload: Payload =
        serde_json::from_value(job.payload.clone()).context("storage-job-invalid")?;
    worker_authorize(config, job, owner, &payload)?;
    let loaded = load_policy()?;
    let binding = loaded
        .policy
        .bindings
        .iter()
        .find(|binding| binding.namespace == payload.namespace)
        .context("storage-policy-binding-missing")?;
    if loaded.sha256 != payload.prepared.policy_sha256
        || binding.generation != payload.prepared.generation
    {
        bail!("storage-policy-generation-changed");
    }
    operation_allowed(binding, &payload.prepared.request)?;
    // Resolve the namespace again on the host. Container/host paths may differ
    // in observations, but a host policy cannot silently protect another root.
    let user = fresh_user(config, &payload.approval)?;
    let host_root = auth::scope_root(config, &user, &payload.prepared.request.scope)?;
    if fs::canonicalize(&host_root)? != binding.path {
        bail!("storage-host-namespace-path-mismatch");
    }
    revalidate(binding, Some(&payload.prepared.identity))?;
    let _lock = binding_lock(binding)?;
    worker_authorize(config, job, owner, &payload)?;
    if load_policy()?.sha256 != loaded.sha256 {
        bail!("storage-policy-changed");
    }
    let authorize = || -> Result<()> {
        worker_authorize(config, job, owner, &payload)?;
        if load_policy()?.sha256 != loaded.sha256 {
            bail!("storage-policy-changed");
        }
        revalidate(binding, Some(&payload.prepared.identity))?;
        Ok(())
    };
    let result = super::actions::execute(config, &payload.prepared, binding, &authorize);
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let still_owned:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM core_jobs WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?)",params![job.id,owner,job.fence,now],|row|row.get(0))?;
    if !still_owned {
        bail!("storage-job-lease-lost-after-execution");
    }
    let success = result.is_ok();
    let detail = match &result {
        Ok(value) => value.clone(),
        Err(error) => {
            json!({"error":error.to_string().split(':').next().unwrap_or("storage-operation-failed"),"inspect_before_retry":true,"kernel_operation_may_continue":matches!(payload.prepared.request.operation,Operation::Scrub|Operation::Receive|Operation::Resume)})
        }
    };
    tx.execute("INSERT INTO native_storage_observations(namespace,operation,generation,policy_sha256,identity,success,detail,checked_at) VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(namespace,operation) DO UPDATE SET generation=excluded.generation,policy_sha256=excluded.policy_sha256,identity=excluded.identity,success=excluded.success,detail=excluded.detail,checked_at=excluded.checked_at",params![payload.namespace,payload.prepared.request.operation.name(),binding.generation,loaded.sha256,serde_json::to_string(&payload.prepared.identity)?,success,detail.to_string(),now])?;
    if payload.prepared.request.operation == Operation::Snapshot {
        tx.execute("UPDATE native_snapshot_records SET state=?,native_ref=?,manifest=?,updated=? WHERE id=? AND job_id=? AND state IN ('queued','creating')",params![if success{"ready"}else{"failed"},detail["native_ref"].as_str(),detail.to_string(),now,payload.prepared.resource_id,job.id])?;
    }
    if payload.prepared.request.operation == Operation::Send {
        if success {
            let bytes = detail["bytes"]
                .as_u64()
                .filter(|bytes| *bytes > 0 && *bytes <= binding.stream_max_bytes)
                .context("storage-stream-result-invalid")?;
            let digest = detail["sha256"]
                .as_str()
                .filter(|value| {
                    value.len() == 64
                        && value
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
                })
                .context("storage-stream-result-invalid")?;
            let changed=tx.execute("UPDATE native_storage_streams SET bytes=?,sha256=?,state='ready',updated=? WHERE id=? AND namespace=? AND generation=? AND policy_sha256=? AND source_identity=? AND state='creating'",params![bytes as i64,digest,now,payload.prepared.resource_id,payload.namespace,binding.generation,loaded.sha256,serde_json::to_string(&payload.prepared.identity)?])?;
            if changed != 1 {
                bail!("storage-stream-publication-conflict");
            }
        } else {
            tx.execute("UPDATE native_storage_streams SET state='failed',updated=? WHERE id=? AND state='creating'",params![now,payload.prepared.resource_id])?;
        }
    }
    if matches!(
        payload.prepared.request.operation,
        Operation::Receive | Operation::Resume
    ) {
        let receive_id = if payload.prepared.request.operation == Operation::Resume {
            payload
                .prepared
                .request
                .receive_id
                .as_deref()
                .context("storage-receive-required")?
        } else {
            &payload.prepared.resource_id
        };
        if success {
            let changed=tx.execute("UPDATE native_storage_receives SET state='ready',manifest=?,updated=? WHERE id=? AND namespace=? AND generation=? AND policy_sha256=? AND source_identity=? AND state IN ('receiving','resumable')",params![detail.to_string(),now,receive_id,payload.namespace,binding.generation,loaded.sha256,serde_json::to_string(&payload.prepared.identity)?])?;
            if changed != 1 {
                bail!("storage-receive-publication-conflict");
            }
        } else {
            tx.execute("UPDATE native_storage_receives SET state='failed',manifest=?,updated=? WHERE id=? AND state='receiving'",params![detail.to_string(),now,receive_id])?;
        }
    }
    tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,?,?,?,?)",params![payload.prepared.user_id,if success{"storage.native.completed"}else{"storage.native.failed"},payload.namespace,json!({"job_id":job.id,"operation":payload.prepared.request.operation,"resource_id":payload.prepared.resource_id,"generation":binding.generation,"fence":job.fence,"result":detail}).to_string(),now])?;
    let changed=tx.execute("UPDATE core_jobs SET state=?,result=?,last_error=?,owner=NULL,lease_expires=0,retry_at=0,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![if success{"succeeded"}else{"failed"},detail.to_string(),detail["error"].as_str(),now,job.id,owner,job.fence,now])?;
    if changed != 1 {
        bail!("storage-job-lease-lost-after-execution");
    }
    tx.commit()?;
    if success {
        crate::perf::job_succeeded();
    } else {
        crate::perf::job_failed(true);
    }
    result
}
fn fail_record(config: &Config, job: &jobs::Job, error: &str) -> Result<()> {
    let conn = db::open(&config.db)?;
    conn.execute("UPDATE native_snapshot_records SET state='failed',manifest=?,updated=? WHERE job_id=? AND state IN ('queued','creating')",params![json!({"error":error,"inspect_before_retry":true}).to_string(),auth::now(),job.id])?;
    Ok(())
}
async fn run_one(config: &Config, owner: &str) -> Result<bool> {
    if unsafe { libc::geteuid() } != 0 {
        bail!("storage-root-required");
    }
    let conn = db::open_readonly(&config.db)?;
    let ready: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_jobs WHERE kind=? AND state='queued' AND retry_at<=?)",
        params![KIND, auth::now()],
        |row| row.get(0),
    )?;
    drop(conn);
    if !ready {
        return Ok(false);
    }
    let Some(permit) = crate::scheduler::try_work(config, KIND, Duration::from_millis(250)).await?
    else {
        return Ok(false);
    };
    let Some(job) = jobs::claim(config, KIND, owner, JOB_LEASE)? else {
        return Ok(false);
    };
    let config2 = config.clone();
    let owner2 = owner.to_owned();
    let job2 = job.clone();
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        execute_job(&config2, &job2, &owner2)
    })
    .await
    .context("storage-worker-join-failed")?;
    match result {
        Ok(_) => {}
        Err(error) => {
            let safe = error
                .to_string()
                .split(':')
                .next()
                .unwrap_or("storage-operation-failed")
                .chars()
                .take(128)
                .collect::<String>();
            if jobs::fail(config, &job, owner, &safe)? != "lost" {
                fail_record(config, &job, &safe)?;
            }
        }
    }
    Ok(true)
}
fn recover_expired(config: &Config) -> Result<()> {
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("UPDATE core_jobs SET state='failed',owner=NULL,lease_expires=0,last_error='storage-interrupted-inspect-before-retry',updated=? WHERE kind=? AND state='running' AND lease_expires<=?",params![now,KIND,now])?;
    tx.execute("UPDATE native_snapshot_records SET state='failed',manifest=?,updated=? WHERE state IN ('queued','creating') AND EXISTS(SELECT 1 FROM core_jobs j WHERE j.id=native_snapshot_records.job_id AND j.state IN ('failed','cancelled'))",params![json!({"error":"storage-job-interrupted","inspect_before_retry":true}).to_string(),now])?;
    tx.commit()?;
    Ok(())
}
pub async fn run_cli(args: Vec<String>) -> Result<()> {
    let action = args.first().map(String::as_str).unwrap_or("help");
    match action{
        "inspect" if args.len()==2=>{println!("{}",serde_json::to_string_pretty(&inspect_target(Path::new(&args[1]))?)?);return Ok(());},
        "validate-policy" if args.len()<=2=>{let loaded=if let Some(path)=args.get(1){load_policy_from(Path::new(path))?}else{load_policy()?};println!("{}",json!({"v":1,"valid":true,"policy_sha256":loaded.sha256,"bindings":loaded.policy.bindings.len(),"filesystem_verified":false}));return Ok(());},
        "observe"|"work-once"|"worker" if args.len()==1=>{},
        _=>bail!("storage-native-command: inspect PATH | validate-policy [PATH] | observe | work-once | worker"),
    }
    let config = Config::load()?;
    db::ensure_current_schema(&config)?;
    if unsafe { libc::geteuid() } != 0 {
        bail!("storage-root-required");
    }
    if action == "observe" {
        let report = tokio::task::spawn_blocking(move || observe_bindings(&config)).await??;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    let owner = format!(
        "native-{}-{}",
        std::process::id(),
        security::random_token(8)
    );
    if action == "work-once" {
        recover_expired(&config)?;
        println!("{}", json!({"v":1,"worked":run_one(&config,&owner).await?}));
        return Ok(());
    }
    let mut last_observed = 0;
    loop {
        let mut wake = jobs::WakeListener::new(&config);
        if auth::now() - last_observed >= 60 {
            let copied = config.clone();
            let _ = tokio::task::spawn_blocking(move || observe_bindings(&copied)).await?;
            recover_expired(&config)?;
            last_observed = auth::now();
        }
        if !run_one(&config, &owner).await? {
            wake.wait(jobs::fallback_poll()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Config, auth::SessionUser) {
        let tmp = tempfile::tempdir().unwrap();
        let config = Config::test(tmp.path());
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        for (id, name) in [
            ("native-admin", "nativeadmin"),
            ("other-admin", "otheradmin"),
        ] {
            conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,'admin','synthetic-not-a-password',0,'active',1)",params![id,name]).unwrap();
        }
        conn.execute("INSERT INTO sessions(id,user_id,csrf,expires,epoch,created) VALUES('native-session','native-admin','csrf',?,0,1)",params![auth::now()+3600]).unwrap();
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("cookie", "nas_session=native-session".parse().unwrap());
        let user = auth::authenticate(
            &config,
            &headers,
            false,
            false,
            "/api/v2/admin/storage/native",
        )
        .unwrap();
        // Synthetic observations exercise API authorization without invoking
        // storage tools or pretending the temporary ext4 directory is ZFS.
        let binding = PolicyBinding {
            namespace: "shared".into(),
            backend: BackendKind::Zfs,
            path: "/srv/native/shared".into(),
            generation: 1,
            dataset: Some("testpool/shared".into()),
            native_id: "42".into(),
            private_root: "/srv/native-private".into(),
            recovery_dataset: Some("testpool/recovery".into()),
            recovery_native_id: Some("43".into()),
            operations: [
                "snapshot",
                "quota",
                "send",
                "receive",
                "clone",
                "restore-clone",
                "scrub",
                "resume",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            quota_ceiling_bytes: Some(1024 * 1024),
            timeout_seconds: 600,
            stream_max_bytes: 1024 * 1024,
        };
        let identity = TargetIdentity {
            path: binding.path.clone(),
            device: 1,
            inode: 256,
            mount: MountIdentity {
                mount_id: 1,
                major_minor: "0:1".into(),
                root: "/".into(),
                mountpoint: binding.path.clone(),
                filesystem: "zfs".into(),
                source: binding.dataset.clone().unwrap(),
                security_options: Vec::new(),
            },
            backend: binding.backend,
            dataset: binding.dataset.clone(),
            native_id: binding.native_id.clone(),
            filesystem_id: "44".into(),
        };
        conn.execute("INSERT INTO native_storage_bindings(namespace,backend,generation,policy_sha256,host_path,dataset,identity,backend_version,state,reason,observed,contract) VALUES('shared','zfs',1,?,?,?,?,?,'configured','synthetic-fixture',?,?)",params!["ab".repeat(32),binding.path.to_str(),binding.dataset,serde_json::to_string(&identity).unwrap(),"fixture",auth::now(),serde_json::to_string(&binding).unwrap()]).unwrap();
        (tmp, config, user)
    }
    fn fixture_with_host_binding(scope: &str) -> (tempfile::TempDir, Config, auth::SessionUser) {
        let (temp, config, user) = fixture();
        let path = match scope {
            "shared" => config.root.join("shared"),
            "home" => config.root.join("homes").join(&user.id),
            _ => panic!("unsupported fixture scope"),
        };
        fs::create_dir_all(&path).unwrap();
        let conn = db::open(&config.db).unwrap();
        let mut value = observation(&conn, "shared").unwrap();
        value.binding.namespace = catalog::namespace(&user, scope);
        value.binding.path = fs::canonicalize(&path).unwrap();
        value.identity.path = value.binding.path.clone();
        value.identity.mount.mountpoint = value.binding.path.clone();
        let metadata = fs::metadata(&path).unwrap();
        value.identity.device = metadata.dev();
        value.identity.inode = metadata.ino();
        conn.execute("UPDATE native_storage_bindings SET namespace=?,host_path=?,contract=?,identity=? WHERE namespace='shared'", params![value.binding.namespace,value.binding.path.to_str(),serde_json::to_string(&value.binding).unwrap(),serde_json::to_string(&value.identity).unwrap()]).unwrap();
        (temp, config, user)
    }
    fn prepared(config: &Config, user: &auth::SessionUser) -> Value {
        prepare(
            config,
            user,
            &json!({"v":1,"scope":"shared","operation":"snapshot","label":"Disposable test"}),
        )
        .unwrap()
    }
    fn grant(config: &Config, user: &auth::SessionUser, target: &str) -> String {
        let conn = db::open(&config.db).unwrap();
        let binding = security_stepup::binding(&conn, user, "native-storage", target).unwrap();
        security_stepup::issue(&conn, config, user, &binding, "password").unwrap()["step_up_token"]
            .as_str()
            .unwrap()
            .into()
    }
    fn queued(config: &Config, user: &auth::SessionUser) -> Value {
        let plan = prepared(config, user);
        let token = grant(config, user, plan["target"].as_str().unwrap());
        enqueue(config, user, &plan["prepared"], &token).unwrap()
    }
    #[test]
    fn enqueue_is_single_use_and_binds_all_reviewed_options() {
        let (_tmp, config, user) = fixture();
        let plan = prepared(&config, &user);
        let token = grant(&config, &user, plan["target"].as_str().unwrap());
        let mut edited = plan["prepared"].clone();
        edited["request"]["label"] = json!("Changed after approval");
        assert!(enqueue(&config, &user, &edited, &token).is_err());
        let result = enqueue(&config, &user, &plan["prepared"], &token).unwrap();
        assert_eq!(result["state"], "queued");
        assert!(enqueue(&config, &user, &plan["prepared"], &token).is_err());
        let conn = db::open_readonly(&config.db).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM core_jobs WHERE kind=?",
                params![KIND],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM native_snapshot_records WHERE owner_id=? AND state='queued'",
                params![user.id],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        assert_eq!(
            job_status(&config, &user, plan["target"].as_str().unwrap()).unwrap()["job_id"],
            result["job_id"]
        );
        let job = job_status(&config, &user, result["job_id"].as_str().unwrap()).unwrap();
        assert!(job.get("payload").is_none());
        assert!(job.get("approval").is_none());
    }
    #[test]
    fn queue_write_failure_rolls_back_factor_consumption() {
        let (_tmp, config, user) = fixture();
        let plan = prepared(&config, &user);
        let token = grant(&config, &user, plan["target"].as_str().unwrap());
        let conn = db::open(&config.db).unwrap();
        conn.execute_batch("CREATE TRIGGER native_fixture_refuse BEFORE INSERT ON native_snapshot_records BEGIN SELECT RAISE(ABORT,'synthetic-write-failure'); END;").unwrap();
        assert!(enqueue(&config, &user, &plan["prepared"], &token).is_err());
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM core_jobs WHERE kind=?",
                params![KIND],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        conn.execute_batch("DROP TRIGGER native_fixture_refuse;")
            .unwrap();
        assert!(enqueue(&config, &user, &plan["prepared"], &token).is_ok());
    }
    #[test]
    fn stale_or_changed_mapping_cannot_use_an_existing_approval() {
        let (_tmp, config, user) = fixture();
        let plan = prepared(&config, &user);
        let token = grant(&config, &user, plan["target"].as_str().unwrap());
        let conn = db::open(&config.db).unwrap();
        conn.execute(
            "UPDATE native_storage_bindings SET observed=?",
            params![auth::now() - OBSERVATION_TTL - 1],
        )
        .unwrap();
        assert!(enqueue(&config, &user, &plan["prepared"], &token).is_err());
        conn.execute(
            "UPDATE native_storage_bindings SET observed=?,policy_sha256=?",
            params![auth::now(), "cd".repeat(32)],
        )
        .unwrap();
        assert!(enqueue(&config, &user, &plan["prepared"], &token).is_err());
        conn.execute(
            "UPDATE native_storage_bindings SET policy_sha256=?",
            params!["ab".repeat(32)],
        )
        .unwrap();
        assert!(enqueue(&config, &user, &plan["prepared"], &token).is_ok());
    }
    #[test]
    fn worker_rechecks_current_admin_role_session_and_job_fence() {
        let (_tmp, config, user) = fixture_with_host_binding("shared");
        queued(&config, &user);
        let job = jobs::claim(&config, KIND, "fixture-worker", JOB_LEASE)
            .unwrap()
            .unwrap();
        let payload: Payload = serde_json::from_value(job.payload.clone()).unwrap();
        assert!(worker_authorize(&config, &job, "fixture-worker", &payload).is_ok());
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE users SET role='user' WHERE id=?", params![user.id])
            .unwrap();
        assert!(worker_authorize(&config, &job, "fixture-worker", &payload).is_err());
        conn.execute("UPDATE users SET role='admin' WHERE id=?", params![user.id])
            .unwrap();
        conn.execute(
            "UPDATE sessions SET revoked=1 WHERE id=?",
            params![user.sid],
        )
        .unwrap();
        assert!(worker_authorize(&config, &job, "fixture-worker", &payload).is_err());
        conn.execute(
            "UPDATE sessions SET revoked=0 WHERE id=?",
            params![user.sid],
        )
        .unwrap();
        conn.execute(
            "UPDATE core_jobs SET lease_fence=lease_fence+1 WHERE id=?",
            params![job.id],
        )
        .unwrap();
        assert!(worker_authorize(&config, &job, "fixture-worker", &payload).is_err());
    }
    #[test]
    fn a_root_switch_invalidates_waiting_native_work_and_late_observations() {
        let (_tmp, config, user) = fixture_with_host_binding("home");
        let namespace = catalog::namespace(&user, "home");
        let conn = db::open(&config.db).unwrap();
        let observed = observation(&conn, &namespace).unwrap();
        let before = observed_namespace_root(&config, &observed.binding).unwrap();
        fs::write(observed.binding.path.join("retained"), b"original source").unwrap();
        let plan = prepare(
            &config,
            &user,
            &json!({"v":1,"scope":"home","operation":"snapshot"}),
        )
        .unwrap();
        let token = grant(&config, &user, plan["target"].as_str().unwrap());
        enqueue(&config, &user, &plan["prepared"], &token).unwrap();
        let job = jobs::claim(&config, KIND, "fixture-worker", JOB_LEASE)
            .unwrap()
            .unwrap();
        let payload: Payload = serde_json::from_value(job.payload.clone()).unwrap();
        assert!(worker_authorize(&config, &job, "fixture-worker", &payload).is_ok());

        // Model a move publishing its signed root while the native worker is
        // waiting to acquire the shared namespace lock. These are ordinary
        // disposable directories; no synthetic fixture runs a ZFS command.
        let mut target = observed.identity.clone();
        target.path = config.root.join("moved/home");
        fs::create_dir_all(&target.path).unwrap();
        fs::write(target.path.join("current"), b"current destination").unwrap();
        let metadata = fs::metadata(&target.path).unwrap();
        target.device = metadata.dev();
        target.inode = metadata.ino();
        target.mount.mountpoint = target.path.clone();
        crate::namespace_move::test_publish_root(&config, &namespace, &target).unwrap();
        assert_eq!(
            auth::scope_root(&config, &user, "home").unwrap(),
            target.path
        );
        assert_eq!(
            worker_authorize(&config, &job, "fixture-worker", &payload)
                .unwrap_err()
                .to_string(),
            "storage-host-namespace-path-mismatch"
        );
        assert_eq!(
            conn.query_row(
                "SELECT state FROM native_storage_bindings WHERE namespace=?",
                params![namespace],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "unavailable"
        );
        assert_eq!(
            observed_namespace_root(&config, &observed.binding)
                .unwrap_err()
                .to_string(),
            "storage-host-namespace-path-mismatch"
        );

        // A slow successful probe from before the switch must not undo the
        // publication's invalidation when it finally records its result.
        let mut writer = db::open(&config.db).unwrap();
        let tx = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let result = record_binding_observation(
            &tx,
            &config,
            &observed.sha256,
            BindingObservation {
                binding: &observed.binding,
                state: "configured",
                reason: "synthetic-probe-before-move".into(),
                identity: serde_json::to_string(&observed.identity).unwrap(),
                version: Some("synthetic; no native command".into()),
                observed: auth::now(),
                root_token: Some(before),
            },
        )
        .unwrap();
        tx.commit().unwrap();
        assert_eq!(result["state"], "unavailable");
        assert_eq!(result["reason"], "namespace-location-changed");
        assert!(observation(&conn, &namespace).is_err());
        assert_eq!(
            fs::read(observed.binding.path.join("retained")).unwrap(),
            b"original source"
        );
        assert_eq!(
            fs::read(target.path.join("current")).unwrap(),
            b"current destination"
        );
    }
    #[test]
    fn worker_rejects_forged_payloads_even_with_an_untouched_receipt() {
        let (_tmp, config, user) = fixture();
        queued(&config, &user);
        let job = jobs::claim(&config, KIND, "fixture-worker", JOB_LEASE)
            .unwrap()
            .unwrap();
        let payload: Payload = serde_json::from_value(job.payload.clone()).unwrap();
        let mut changed = payload.clone();
        changed.prepared.request.label = "forged payload".into();
        assert!(worker_authorize(&config, &job, "fixture-worker", &changed).is_err());
        let mut changed = payload.clone();
        changed.namespace = "home:other-admin".into();
        assert!(worker_authorize(&config, &job, "fixture-worker", &changed).is_err());
        let conn = db::open(&config.db).unwrap();
        conn.execute(
            "UPDATE core_jobs SET submitter_id='other-admin' WHERE id=?",
            params![job.id],
        )
        .unwrap();
        assert!(worker_authorize(&config, &job, "fixture-worker", &payload).is_err());
    }
    #[test]
    fn a_configured_filesystem_is_not_reported_as_a_verified_operation() {
        let (_tmp, config, user) = fixture();
        let result = status(&config, &user, "shared").unwrap();
        assert_eq!(
            result["profile"]["features"]["native_snapshot"]["configured"],
            true
        );
        assert_eq!(
            result["profile"]["features"]["native_snapshot"]["verified"],
            false
        );
        assert_eq!(result["profile"]["capabilities"]["native_snapshot"], false);
        let conn = db::open(&config.db).unwrap();
        let identity: String = conn
            .query_row(
                "SELECT identity FROM native_storage_bindings WHERE namespace='shared'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        conn.execute("INSERT INTO native_storage_observations(namespace,operation,generation,policy_sha256,identity,success,detail,checked_at) VALUES('shared','quota',1,?,?,1,?,?)",params!["ab".repeat(32),identity,json!({"quota_bytes":1024,"native_property_applied":true,"write_limit_tested":false}).to_string(),auth::now()]).unwrap();
        let result = status(&config, &user, "shared").unwrap();
        assert_eq!(
            result["profile"]["features"]["native_quota"]["active"],
            true
        );
        assert_eq!(
            result["profile"]["features"]["native_quota"]["verified"],
            false
        );
        assert_eq!(result["profile"]["capabilities"]["native_quota"], false);
    }
    #[test]
    fn native_snapshot_inventory_revalidates_access_and_preserves_its_contract() {
        let (_tmp, config, user) = fixture();
        let request = queued(&config, &user);
        let rows = list_snapshots(&config, &user, Some("shared")).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], request["resource_id"]);
        assert_eq!(rows[0]["native"], true);
        assert_eq!(rows[0]["application_recovery_point"], false);
        assert_eq!(rows[0]["restore_mode"], "new-private-clone");
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE users SET role='user' WHERE id=?", params![user.id])
            .unwrap();
        assert!(list_snapshots(&config, &user, None).is_err());
    }
}
