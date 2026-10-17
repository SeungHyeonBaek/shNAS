use super::*;
use std::{cell::Cell, os::fd::AsRawFd};

#[path = "namespace_move_barrier.rs"]
mod barrier;

struct Execution<'a> {
    config: &'a Config,
    job: &'a jobs::Job,
    owner: &'a str,
    payload: &'a Payload,
    source: TargetIdentity,
    target: TargetIdentity,
    move_fence: i64,
    native_lock: &'a native::RegisteredNamespaceLock,
    deadline: Instant,
    next_check: Cell<Instant>,
    next_heartbeat: Cell<Instant>,
}
fn fresh_user(config: &Config, payload: &Payload) -> Result<auth::SessionUser> {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        "cookie",
        axum::http::HeaderValue::from_str(&format!(
            "nas_session={}",
            payload.approval.binding.session_id
        ))
        .context("namespace-move-approval-invalid")?,
    );
    let user = auth::authenticate(config, &headers, false, true, "/api/v2/admin/storage/moves")
        .map_err(|_| anyhow::anyhow!("namespace-move-session-invalid"))?;
    if user.id != payload.prepared.user_id || user.id != payload.approval.binding.user_id {
        bail!("namespace-move-approval-user-changed");
    }
    Ok(user)
}
fn authorize(conn: &Connection, config: &Config, payload: &Payload, fresh: bool) -> Result<()> {
    let user = fresh_user(config, payload)?;
    require_admin(conn, &user)?;
    if scope_namespace(conn, config, &user, &payload.prepared.request.scope)? != payload.namespace {
        bail!("namespace-move-approval-namespace-changed");
    }
    security_stepup::check_binding(conn, &user, &payload.approval.binding)?;
    if fresh {
        security_stepup::check_queued(
            conn,
            config,
            &payload.approval,
            "native-storage",
            &payload.prepared.target()?,
        )?;
    }
    crate::lifecycle::require_writable(config)?;
    Ok(())
}
fn job_owned(conn: &Connection, job: &jobs::Job, owner: &str, submitter: &str) -> Result<()> {
    let allowed:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM core_jobs WHERE id=? AND kind=? AND submitter_id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>? AND max_attempts=1 AND attempts=1)",params![job.id,KIND,submitter,owner,job.fence,auth::now()],|r|r.get(0))?;
    if !allowed {
        bail!("namespace-move-job-lease-lost");
    }
    Ok(())
}
fn current_policy(config: &Config, payload: &Payload) -> Result<()> {
    let loaded = load_policy(config)?;
    if loaded.sha256 != payload.prepared.policy_sha256
        || !loaded
            .policy
            .bindings
            .iter()
            .any(|binding| binding == &payload.prepared.binding)
    {
        bail!("namespace-move-root-policy-changed");
    }
    if payload.namespace == "shared" {
        bail!("namespace-move-smb-remap-unimplemented");
    }
    if relative_root(config, &payload.prepared.binding.source.path)?
        != payload.prepared.source_relative
        || relative_root(config, &payload.prepared.binding.target.path)?
            != payload.prepared.target_relative
    {
        bail!("namespace-move-host-root-changed");
    }
    Ok(())
}
impl Execution<'_> {
    fn owned(&self, conn: &Connection, fresh: bool) -> Result<()> {
        job_owned(conn, self.job, self.owner, &self.payload.prepared.user_id)?;
        let owned:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM namespace_moves WHERE id=? AND namespace=? AND job_id=? AND lease_owner=? AND lease_generation=? AND lease_until>?)",params![self.payload.prepared.move_id,self.payload.namespace,self.job.id,self.owner,self.move_fence,auth::now()],|r|r.get(0))?;
        if !owned {
            bail!("namespace-move-execution-fence-lost");
        }
        authorize(conn, self.config, self.payload, fresh)?;
        Ok(())
    }
    fn tick(&self) -> Result<()> {
        let now = Instant::now();
        if now >= self.deadline {
            bail!("namespace-move-deadline");
        }
        if now >= self.next_heartbeat.get() {
            let mut conn = db::open(&self.config.db)?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            self.owned(&tx, false)?;
            let stamp = auth::now();
            let jobs_changed=tx.execute("UPDATE core_jobs SET lease_expires=?,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![stamp+JOB_LEASE,stamp,self.job.id,self.owner,self.job.fence,stamp])?;
            let moves_changed=tx.execute("UPDATE namespace_moves SET lease_until=?,updated=? WHERE id=? AND job_id=? AND lease_owner=? AND lease_generation=? AND lease_until>?",params![stamp+JOB_LEASE,stamp,self.payload.prepared.move_id,self.job.id,self.owner,self.move_fence,stamp])?;
            if jobs_changed != 1 || moves_changed != 1 {
                bail!("namespace-move-execution-fence-lost");
            }
            tx.commit()?;
            self.next_heartbeat.set(now + Duration::from_secs(5));
        }
        if now >= self.next_check.get() {
            let conn = db::open_readonly(&self.config.db)?;
            self.owned(&conn, false)?;
            current_policy(self.config, self.payload)?;
            self.native_lock.check()?;
            self.next_check.set(now + Duration::from_secs(1));
        }
        Ok(())
    }
    fn fresh_boundary(&self) -> Result<()> {
        self.tick()?;
        current_policy(self.config, self.payload)?;
        self.native_lock.check()?;
        let conn = db::open_readonly(&self.config.db)?;
        self.owned(&conn, true)?;
        if self.payload.prepared.binding.source.inspect()? != self.source
            || self.payload.prepared.binding.target.inspect()? != self.target
        {
            bail!("namespace-move-mounted-identity-changed");
        }
        if native::checked_directory(&self.source.path)?
            .metadata()?
            .uid()
            != 0
        {
            bail!("namespace-move-source-root-owner-required");
        }
        Ok(())
    }
    fn row(&self) -> Result<Move> {
        let conn = db::open_readonly(&self.config.db)?;
        self.owned(&conn, false)?;
        move_record(&conn, &self.payload.prepared.move_id)
    }
    fn phase(&self, phase: &str) -> Result<()> {
        let mut conn = db::open(&self.config.db)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.owned(&tx, false)?;
        tx.execute(
            "UPDATE namespace_moves SET phase=?,updated=? WHERE id=?",
            params![phase, auth::now(), self.payload.prepared.move_id],
        )?;
        tx.commit()?;
        Ok(())
    }
    fn native_guard(&self, row: &Move) -> Result<()> {
        verified_guard(self.config, row, &barrier::kernel_release()?)?;
        if !native::read_only(&self.source)? {
            bail!("namespace-move-source-not-frozen");
        }
        if native::checked_directory(&self.source.path)?
            .metadata()?
            .uid()
            != 0
        {
            bail!("namespace-move-kernel-guard-unverified");
        }
        Ok(())
    }
}

fn signed_guard(config: &Config, row: &Move, mut guard: Value) -> Result<Value> {
    guard
        .as_object_mut()
        .context("namespace-move-kernel-guard-invalid")?
        .remove("seal");
    let mut bytes = b"shnas/namespace-move-kernel-guard/v1\0".to_vec();
    bytes.extend(serde_json::to_vec(&(
        &row.id,
        &row.namespace,
        &row.binding,
        &row.policy_sha256,
        &guard,
    ))?);
    let seal = hex::encode(security::hmac_sha256(config.secret.as_ref(), &bytes));
    guard["seal"] = json!(seal);
    Ok(guard)
}
fn check_guard(config: &Config, row: &Move, guard: &Value) -> Result<()> {
    let observed = guard["seal"]
        .as_str()
        .context("namespace-move-kernel-guard-unsealed")?;
    let expected = signed_guard(config, row, guard.clone())?;
    if !valid_digest(observed)
        || !bool::from(
            observed.as_bytes().ct_eq(
                expected["seal"]
                    .as_str()
                    .context("namespace-move-kernel-guard-invalid")?
                    .as_bytes(),
            ),
        )
    {
        bail!("namespace-move-kernel-guard-authentication-failed");
    }
    Ok(())
}
fn verified_guard(config: &Config, row: &Move, kernel: &str) -> Result<()> {
    if !row.source_frozen {
        bail!("namespace-move-source-not-frozen");
    }
    let guard = row
        .guard
        .as_ref()
        .context("namespace-move-kernel-guard-unverified")?;
    check_guard(config, row, guard)?;
    if guard["existing_fd_denied"] != true
        || guard["existing_dirty_shared_mapping_denied"] != true
        || guard["source_root_owned_by_root"] != true
        || guard["kernel_release"].as_str() != Some(kernel)
    {
        bail!("namespace-move-kernel-guard-unverified");
    }
    Ok(())
}

fn sql_number(value: u64) -> Result<i64> {
    i64::try_from(value).context("namespace-move-size-overflow")
}
struct Checkpoints<'a, 'b> {
    execution: &'a Execution<'b>,
    conn: db::DbConnection,
    pending: Vec<tree::Entry>,
    last_flush: Instant,
}
impl<'a, 'b> Checkpoints<'a, 'b> {
    fn new(execution: &'a Execution<'b>) -> Result<Self> {
        Ok(Self {
            execution,
            conn: db::open(&execution.config.db)?,
            pending: Vec::new(),
            last_flush: Instant::now(),
        })
    }
    fn entry(&mut self, value: &tree::Entry) -> Result<Option<String>> {
        if value.kind == tree::Kind::File && value.sha256.is_none() {
            let row=self.conn.query_row("SELECT source_fingerprint,content_sha256 FROM namespace_move_entries WHERE move_id=? AND relative_path=? AND phase IN ('copied','verified')",params![self.execution.payload.prepared.move_id,value.path],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?))).optional()?;
            return Ok(row
                .filter(|(fingerprint, _)| {
                    *fingerprint == serde_json::to_string(&value.fingerprint).unwrap_or_default()
                })
                .and_then(|(_, hash)| hash.filter(|value| valid_digest(value))));
        }
        self.pending.push(value.clone());
        if self.pending.len() >= 64 || self.last_flush.elapsed() >= Duration::from_secs(3) {
            self.flush()?;
        }
        Ok(value.sha256.clone())
    }
    fn flush(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        self.execution.tick()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.execution.owned(&tx, false)?;
        for entry in &self.pending {
            tx.execute("INSERT INTO namespace_move_entries(move_id,relative_path,kind,source_fingerprint,metadata_json,content_sha256,bytes,phase,updated) VALUES(?,?,?,?,?,?,?,'copied',?) ON CONFLICT(move_id,relative_path) DO UPDATE SET kind=excluded.kind,source_fingerprint=excluded.source_fingerprint,target_fingerprint=NULL,metadata_json=excluded.metadata_json,content_sha256=excluded.content_sha256,bytes=excluded.bytes,phase='copied',updated=excluded.updated",params![self.execution.payload.prepared.move_id,entry.path,entry.kind.name(),serde_json::to_string(&entry.fingerprint)?,serde_json::to_string(entry)?,entry.sha256,sql_number(if matches!(entry.kind,tree::Kind::File|tree::Kind::Hardlink){entry.fingerprint.len}else{0})?,auth::now()])?;
        }
        tx.commit()?;
        self.pending.clear();
        self.last_flush = Instant::now();
        Ok(())
    }
}
fn copy(execution: &Execution<'_>) -> Result<Value> {
    if native::read_only(&execution.source)? || native::read_only(&execution.target)? {
        bail!("namespace-move-copy-requires-writable-source-and-target");
    }
    private_container(&execution.payload.prepared.binding, false)?;
    execution.phase("copying")?;
    let source = tree::Root::open(&execution.source.path, execution.source.backend)?;
    let target = tree::Root::open(&execution.target.path, execution.target.backend)?;
    let binding = &execution.payload.prepared.binding;
    let manifest = tree::scan(
        &source,
        binding.max_entries,
        binding.max_bytes,
        false,
        &mut || execution.tick(),
    )?;
    let mut checkpoints = Checkpoints::new(execution)?;
    let copied = tree::copy_tree(
        &source,
        &target,
        manifest,
        binding.max_entries,
        binding.max_bytes,
        &mut || execution.tick(),
        &mut |entry| checkpoints.entry(entry),
    )?;
    checkpoints.flush()?;
    drop(checkpoints);
    let mut conn = db::open(&execution.config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    execution.owned(&tx, false)?;
    tx.execute("UPDATE namespace_moves SET phase='copied',manifest_files=?,manifest_bytes=?,copied_bytes=?,manifest_sha256=NULL,verification_mac=NULL,updated=? WHERE id=?",params![sql_number(copied.files)?,sql_number(copied.bytes)?,sql_number(copied.bytes)?,auth::now(),execution.payload.prepared.move_id])?;
    tx.commit()?;
    Ok(
        json!({"phase":"copied","files":copied.files,"bytes":copied.bytes,"hash_verified":false,"source_frozen":false,"next":"quiesce","new_step_up_required":true}),
    )
}

fn freeze(execution: &Execution<'_>) -> Result<()> {
    let binding = &execution.payload.prepared.binding;
    execution.fresh_boundary()?;
    private_container(binding, false)?;
    if native::read_only(&execution.source)? {
        bail!("namespace-move-frozen-without-proof-cancel-required");
    }
    if native::read_only(&execution.target)? {
        bail!("namespace-move-target-readonly");
    }
    same_quota_contract(&execution.source, &execution.target)?;
    let probe = barrier::WriterProbe::new(&execution.source.path)?;
    let intent = signed_guard(
        execution.config,
        &execution.row()?,
        json!({"v":1,"attempted":true,"existing_fd_denied":false,"existing_dirty_shared_mapping_denied":false,"source_root_owned_by_root":true,"kernel_release":barrier::kernel_release()?}),
    )?;
    {
        let mut conn = db::open(&execution.config.db)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        execution.owned(&tx, true)?;
        assert_location_phase(&tx, execution.config, &execution.payload.prepared)?;
        no_pending_writes(&tx, &execution.payload.namespace)?;
        let existing = tx
            .query_row(
                "SELECT move_id,source_generation FROM namespace_write_barriers WHERE namespace=?",
                params![execution.payload.namespace],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?;
        if existing.is_some_and(|(id, generation)| {
            id != execution.payload.prepared.move_id
                || generation != execution.payload.prepared.source_generation
        }) {
            bail!("namespace-move-another-write-barrier");
        }
        tx.execute("INSERT INTO namespace_write_barriers(namespace,move_id,source_generation,created) VALUES(?,?,?,?) ON CONFLICT(namespace) DO NOTHING",params![execution.payload.namespace,execution.payload.prepared.move_id,execution.payload.prepared.source_generation,auth::now()])?;
        tx.execute(
            "UPDATE namespace_moves SET phase='quiescing',kernel_guard_json=?,updated=? WHERE id=?",
            params![
                intent.to_string(),
                auth::now(),
                execution.payload.prepared.move_id
            ],
        )?;
        tx.commit()?;
    }
    execution.fresh_boundary()?;
    native::set_read_only(&execution.source, true)?;
    {
        let mut conn = db::open(&execution.config.db)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        execution.owned(&tx, false)?;
        tx.execute(
            "UPDATE namespace_moves SET phase='frozen',source_frozen=1,updated=? WHERE id=?",
            params![auth::now(), execution.payload.prepared.move_id],
        )?;
        tx.commit()?;
    }
    // If any check fails, the source remains read-only and the application
    // barrier remains installed. Only a fresh explicit cancel may thaw it.
    let guard = signed_guard(execution.config, &execution.row()?, probe.verify_denial()?)?;
    let mut conn = db::open(&execution.config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    execution.owned(&tx, false)?;
    tx.execute(
        "UPDATE namespace_moves SET kernel_guard_json=?,updated=? WHERE id=? AND source_frozen=1",
        params![
            guard.to_string(),
            auth::now(),
            execution.payload.prepared.move_id
        ],
    )?;
    tx.commit()?;
    Ok(())
}

fn verification_mac(
    config: &Config,
    row: &Move,
    entries: &[(tree::Entry, tree::Fingerprint)],
) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(b"shnas/namespace-move-verification/v1\0");
    hash.update(serde_json::to_vec(&(
        &row.id,
        &row.namespace,
        row.source_generation,
        &row.binding,
        &row.policy_sha256,
        &row.source,
        &row.target,
        &row.guard,
        &row.manifest_sha256,
        row.files,
        row.bytes,
    ))?);
    let mut sorted = entries.iter().collect::<Vec<_>>();
    sorted.sort_by(|a, b| a.0.path.cmp(&b.0.path));
    for entry in sorted {
        let raw = serde_json::to_vec(entry)?;
        hash.update((raw.len() as u64).to_le_bytes());
        hash.update(raw);
    }
    Ok(hex::encode(security::hmac_sha256(
        config.secret.as_ref(),
        &hash.finalize(),
    )))
}
fn persist_verified(
    execution: &Execution<'_>,
    source: &tree::Manifest,
    target: &tree::Manifest,
) -> Result<()> {
    if source.digest()? != target.digest()? || source.entries.len() != target.entries.len() {
        bail!("namespace-move-copy-verification-failed");
    }
    let entries = source
        .entries
        .iter()
        .zip(&target.entries)
        .map(|(a, b)| {
            if a.path != b.path {
                bail!("namespace-move-copy-verification-failed");
            }
            Ok((a.clone(), b.fingerprint.clone()))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut row = execution.row()?;
    row.source = execution.source.clone();
    row.target = execution.target.clone();
    row.manifest_sha256 = Some(source.digest()?);
    row.files = source.files;
    row.bytes = source.bytes;
    let mac = verification_mac(execution.config, &row, &entries)?;
    let mut conn = db::open(&execution.config.db)?;
    {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        execution.owned(&tx, false)?;
        tx.execute("UPDATE namespace_moves SET verification_mac=NULL,manifest_sha256=NULL WHERE id=? AND phase='verifying'",params![row.id])?;
        tx.execute(
            "DELETE FROM namespace_move_entries WHERE move_id=?",
            params![row.id],
        )?;
        tx.commit()?;
    }
    // Store a bounded batch per transaction; an otherwise valid large tree
    // must not monopolize SQLite's writer while other namespaces are active.
    for chunk in entries.chunks(128) {
        execution.tick()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        execution.owned(&tx, false)?;
        for (entry, target) in chunk {
            tx.execute("INSERT INTO namespace_move_entries(move_id,relative_path,kind,source_fingerprint,target_fingerprint,metadata_json,content_sha256,bytes,phase,updated) VALUES(?,?,?,?,?,?,?,?,'pending',?)",params![row.id,entry.path,entry.kind.name(),serde_json::to_string(&entry.fingerprint)?,serde_json::to_string(target)?,serde_json::to_string(entry)?,entry.sha256,sql_number(if matches!(entry.kind,tree::Kind::File|tree::Kind::Hardlink){entry.fingerprint.len}else{0})?,auth::now()])?;
        }
        tx.commit()?;
    }
    execution.tick()?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    execution.owned(&tx, false)?;
    if tx.execute(
        "UPDATE namespace_move_entries SET phase='verified' WHERE move_id=? AND phase='pending'",
        params![row.id],
    )? != entries.len()
    {
        bail!("namespace-move-verification-record-changed");
    }
    tx.execute("UPDATE namespace_moves SET phase='verified',source_identity_json=?,target_identity_json=?,manifest_sha256=?,verification_mac=?,manifest_files=?,manifest_bytes=?,copied_bytes=?,updated=? WHERE id=?",params![serde_json::to_string(&row.source)?,serde_json::to_string(&row.target)?,row.manifest_sha256,mac,sql_number(source.files)?,sql_number(source.bytes)?,sql_number(source.bytes)?,auth::now(),row.id])?;
    tx.commit()?;
    Ok(())
}
fn quiesce(execution: &Execution<'_>) -> Result<Value> {
    let row = execution.row()?;
    if row.source_frozen {
        execution.native_guard(&row)?;
    } else {
        freeze(execution)?;
    }
    private_container(&execution.payload.prepared.binding, false)?;
    execution.phase("verifying")?;
    let binding = &execution.payload.prepared.binding;
    let source = tree::Root::open(&execution.source.path, execution.source.backend)?;
    let target = tree::Root::open(&execution.target.path, execution.target.backend)?;
    let plan = tree::scan(
        &source,
        binding.max_entries,
        binding.max_bytes,
        false,
        &mut || execution.tick(),
    )?;
    let mut checkpoints = Checkpoints::new(execution)?;
    tree::copy_tree(
        &source,
        &target,
        plan,
        binding.max_entries,
        binding.max_bytes,
        &mut || execution.tick(),
        &mut |entry| checkpoints.entry(entry),
    )?;
    checkpoints.flush()?;
    drop(checkpoints);
    let proof = tree::verify_trees(
        &source,
        &target,
        binding.max_entries,
        binding.max_bytes,
        &mut || execution.tick(),
    )?;
    // Capture target metadata after hashing while it is still inaccessible to
    // unprivileged processes. Source hashes remain authoritative.
    let mut target_proof = tree::scan(
        &target,
        binding.max_entries,
        binding.max_bytes,
        false,
        &mut || execution.tick(),
    )?;
    if proof.entries.len() != target_proof.entries.len() {
        bail!("namespace-move-copy-verification-failed");
    }
    for (a, b) in proof.entries.iter().zip(&mut target_proof.entries) {
        if a.path != b.path || a.kind != b.kind || a.attributes != b.attributes || a.link != b.link
        {
            bail!("namespace-move-copy-verification-failed");
        }
        b.sha256 = a.sha256.clone();
    }
    execution.native_guard(&execution.row()?)?;
    same_quota_contract(&execution.source, &execution.target)?;
    persist_verified(execution, &proof, &target_proof)?;
    Ok(
        json!({"phase":"verified","files":proof.files,"bytes":proof.bytes,"manifest_sha256":proof.digest()?,"source_frozen":true,"hash_verified":true,"next":"commit","new_step_up_required":true}),
    )
}

fn verified_entries(
    conn: &Connection,
    row: &Move,
) -> Result<Vec<(tree::Entry, tree::Fingerprint)>> {
    let count: i64 = conn.query_row(
        "SELECT count(*) FROM namespace_move_entries WHERE move_id=?",
        params![row.id],
        |r| r.get(0),
    )?;
    if count < 1 || count as usize > row.binding.max_entries {
        bail!("namespace-move-verification-record-invalid");
    }
    let mut statement=conn.prepare("SELECT relative_path,kind,source_fingerprint,target_fingerprint,metadata_json,content_sha256,phase FROM namespace_move_entries WHERE move_id=? ORDER BY relative_path")?;
    let mut rows = statement.query(params![row.id])?;
    let mut result = Vec::new();
    let mut bytes = 0usize;
    while let Some(record) = rows.next()? {
        let path: Vec<u8> = record.get(0)?;
        let kind: String = record.get(1)?;
        let source: String = record.get(2)?;
        let target: String = record.get(3)?;
        let entry: String = record.get(4)?;
        let sha: Option<String> = record.get(5)?;
        let phase: String = record.get(6)?;
        bytes = bytes
            .checked_add(path.len() + source.len() + target.len() + entry.len())
            .context("namespace-move-manifest-budget")?;
        if bytes > 128 * 1024 * 1024
            || source.len() > 1024
            || target.len() > 1024
            || entry.len() > 1024 * 1024
            || phase != "verified"
        {
            bail!("namespace-move-verification-record-invalid");
        }
        let entry: tree::Entry = serde_json::from_str(&entry)?;
        let target: tree::Fingerprint = serde_json::from_str(&target)?;
        if entry.path != path
            || entry.kind.name() != kind
            || serde_json::to_string(&entry.fingerprint)? != source
            || entry.sha256 != sha
        {
            bail!("namespace-move-verification-record-invalid");
        }
        result.push((entry, target));
    }
    if result.len() != count as usize {
        bail!("namespace-move-verification-record-invalid");
    }
    Ok(result)
}
fn authenticated_entries(
    conn: &Connection,
    config: &Config,
    row: &Move,
) -> Result<Vec<(tree::Entry, tree::Fingerprint)>> {
    if !matches!(row.phase.as_str(), "verified" | "committing") {
        bail!("namespace-move-verification-record-invalid");
    }
    let entries = verified_entries(conn, row)?;
    let expected = row
        .verification_mac
        .as_deref()
        .context("namespace-move-verification-unsealed")?;
    if !bool::from(
        expected
            .as_bytes()
            .ct_eq(verification_mac(config, row, &entries)?.as_bytes()),
    ) {
        bail!("namespace-move-verification-authentication-failed");
    }
    let mut files = 0u64;
    let mut bytes = 0u64;
    for (entry, _) in &entries {
        if matches!(entry.kind, tree::Kind::File | tree::Kind::Hardlink) {
            files = files
                .checked_add(1)
                .context("namespace-move-size-overflow")?;
            bytes = bytes
                .checked_add(entry.fingerprint.len)
                .context("namespace-move-size-overflow")?;
        }
    }
    let manifest = tree::Manifest {
        entries: entries.iter().map(|(entry, _)| entry.clone()).collect(),
        files,
        bytes,
    };
    if row.files != files
        || row.bytes != bytes
        || bytes > row.binding.max_bytes
        || row.manifest_sha256.as_deref() != Some(manifest.digest()?.as_str())
    {
        bail!("namespace-move-verification-record-invalid");
    }
    Ok(entries)
}
fn verify_still_current(execution: &Execution<'_>, allow_exposed: bool) -> Result<Move> {
    let row = execution.row()?;
    let conn = db::open_readonly(&execution.config.db)?;
    let entries = authenticated_entries(&conn, execution.config, &row)?;
    drop(conn);
    execution.native_guard(&row)?;
    private_container(&row.binding, allow_exposed)?;
    if native::read_only(&execution.target)? {
        bail!("namespace-move-target-readonly");
    }
    let source = tree::Root::open(&execution.source.path, execution.source.backend)?;
    let target = tree::Root::open(&execution.target.path, execution.target.backend)?;
    let mut current_source = tree::scan(
        &source,
        row.binding.max_entries,
        row.binding.max_bytes,
        false,
        &mut || execution.tick(),
    )?;
    let mut current_target = tree::scan(
        &target,
        row.binding.max_entries,
        row.binding.max_bytes,
        false,
        &mut || execution.tick(),
    )?;
    current_source.entries.sort_by(|a, b| a.path.cmp(&b.path));
    current_target.entries.sort_by(|a, b| a.path.cmp(&b.path));
    if current_source.entries.len() != entries.len()
        || current_target.entries.len() != entries.len()
    {
        bail!("namespace-move-verified-tree-changed");
    }
    for ((expected, target_fp), (a, b)) in entries
        .iter()
        .zip(current_source.entries.iter().zip(&current_target.entries))
    {
        if expected.path != a.path
            || expected.path != b.path
            || expected.fingerprint != a.fingerprint
            || target_fp != &b.fingerprint
            || expected.kind != a.kind
            || expected.kind != b.kind
            || expected.attributes != a.attributes
            || expected.attributes != b.attributes
            || expected.link != a.link
            || expected.link != b.link
        {
            bail!("namespace-move-verified-tree-changed");
        }
    }
    same_quota_contract(&execution.source, &execution.target)?;
    Ok(row)
}
fn commit(execution: &Execution<'_>) -> Result<Value> {
    let row = verify_still_current(execution, false)?;
    if row.phase != "verified" {
        bail!("namespace-move-phase-invalid");
    }
    execution.fresh_boundary()?;
    {
        let mut conn = db::open(&execution.config.db)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        execution.owned(&tx, true)?;
        let current = move_record(&tx, &row.id)?;
        if current.phase != "verified"
            || current.verification_mac != row.verification_mac
            || current.manifest_sha256 != row.manifest_sha256
        {
            bail!("namespace-move-verification-changed");
        }
        assert_location_phase(&tx, execution.config, &execution.payload.prepared)?;
        no_pending_writes(&tx, &row.namespace)?;
        let barrier:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM namespace_write_barriers WHERE namespace=? AND move_id=? AND source_generation=?)",params![row.namespace,row.id,row.source_generation],|r|r.get(0))?;
        if !barrier {
            bail!("namespace-move-write-barrier-lost");
        }
        write_location(
            &tx,
            execution.config,
            &Location {
                namespace: row.namespace.clone(),
                generation: row.target_generation,
                relative_root: row.target_relative.clone(),
                identity: execution.target.clone(),
                move_id: row.id.clone(),
                state: "activating".into(),
                updated: auth::now(),
            },
        )?;
        tx.execute(
            "UPDATE namespace_moves SET phase='committing',retained_until=?,updated=? WHERE id=?",
            params![
                auth::now() + row.binding.retention_seconds,
                auth::now(),
                row.id
            ],
        )?;
        tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'storage.move.location-published',?,?,?)",params![execution.payload.prepared.user_id,row.namespace,json!({"move_id":row.id,"source_generation":row.source_generation,"target_generation":row.target_generation,"state":"activating","source_readonly":true}).to_string(),auth::now()])?;
        tx.commit()?;
        jobs::wake(execution.config);
    }
    activate(execution, false)
}
fn activate(execution: &Execution<'_>, recovery: bool) -> Result<Value> {
    let binding = &execution.payload.prepared.binding;
    let mut container = private_container(binding, false).ok();
    let already_exposed = container.is_none();
    if already_exposed {
        container = Some(private_container(binding, true)?);
    }
    if recovery {
        verify_still_current(execution, already_exposed)?;
    }
    execution.fresh_boundary()?;
    let row = execution.row()?;
    execution.native_guard(&row)?;
    if row.phase != "committing" {
        bail!("namespace-move-phase-invalid");
    }
    {
        let conn = db::open_readonly(&execution.config.db)?;
        execution.owned(&conn, true)?;
        let mapped = location(&conn, execution.config, &row.namespace)?
            .context("namespace-move-location-missing")?;
        if mapped.state != "activating"
            || mapped.move_id != row.id
            || mapped.relative_root != row.target_relative
            || mapped.generation != row.target_generation
        {
            bail!("namespace-move-location-generation-changed");
        }
    }
    let container = container.context("namespace-move-private-container-required")?;
    if !already_exposed {
        if unsafe { libc::fchmod(container.as_raw_fd(), 0o755) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        container.sync_all()?;
    }
    private_container(binding, true)?;
    let mut conn = db::open(&execution.config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    execution.owned(&tx, true)?;
    let mut mapped = location(&tx, execution.config, &row.namespace)?
        .context("namespace-move-location-missing")?;
    if mapped.state != "activating"
        || mapped.move_id != row.id
        || mapped.generation != row.target_generation
        || mapped.relative_root != row.target_relative
    {
        bail!("namespace-move-location-generation-changed");
    }
    mapped.state = "active".into();
    mapped.updated = auth::now();
    write_location(&tx, execution.config, &mapped)?;
    tx.execute("UPDATE namespace_moves SET phase='committed',committed=?,updated=? WHERE id=? AND phase='committing'",params![auth::now(),auth::now(),row.id])?;
    if tx.execute("DELETE FROM namespace_write_barriers WHERE namespace=? AND move_id=? AND source_generation=?",params![row.namespace,row.id,row.source_generation])?!=1{bail!("namespace-move-write-barrier-lost");}
    tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'storage.move.completed',?,?,?)",params![execution.payload.prepared.user_id,row.namespace,json!({"move_id":row.id,"generation":row.target_generation,"manifest_sha256":row.manifest_sha256,"source_retained_until":row.retained_until,"source_readonly":true}).to_string(),auth::now()])?;
    // Existing content IDs and ACLs stay in their namespace. Refresh only the
    // physical observations after the atomic root switch.
    jobs::enqueue_in(
        &tx,
        "catalog.reconcile",
        Some(&row.namespace),
        &json!({"namespace":row.namespace}),
        3,
    )?;
    tx.commit()?;
    jobs::wake(execution.config);
    Ok(
        json!({"phase":"committed","generation":row.target_generation,"manifest_sha256":row.manifest_sha256,"source_retained_until":row.retained_until,"source_deleted":false,"source_readonly":true,"automatic_rollback":false}),
    )
}
fn cancel(execution: &Execution<'_>) -> Result<Value> {
    execution.fresh_boundary()?;
    let row = execution.row()?;
    if !phase_allowed(Operation::Cancel, &row.phase) {
        bail!("namespace-move-cancel-after-publication-refused");
    }
    private_container(&row.binding, false)?;
    {
        let conn = db::open_readonly(&execution.config.db)?;
        assert_location_phase(&conn, execution.config, &execution.payload.prepared)?;
    }
    if native::read_only(&execution.source)? {
        if !row.source_frozen
            && !row
                .guard
                .as_ref()
                .is_some_and(|guard| guard["attempted"] == true)
        {
            bail!("namespace-move-preexisting-readonly-cancel-refused");
        }
        check_guard(
            execution.config,
            &row,
            row.guard
                .as_ref()
                .context("namespace-move-kernel-guard-unsealed")?,
        )?;
        // Freshly approved cancellation is the only rollback before mapping
        // publication. It preserves every source and staged target entry.
        native::set_read_only(&execution.source, false)?;
    }
    if native::read_only(&execution.source)? {
        bail!("namespace-move-cancel-source-not-writable");
    }
    let mut conn = db::open(&execution.config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    execution.owned(&tx, true)?;
    assert_location_phase(&tx, execution.config, &execution.payload.prepared)?;
    tx.execute("DELETE FROM namespace_write_barriers WHERE namespace=? AND move_id=? AND source_generation=?",params![row.namespace,row.id,row.source_generation])?;
    tx.execute(
        "UPDATE namespace_moves SET phase='cancelled',source_frozen=0,updated=? WHERE id=?",
        params![auth::now(), row.id],
    )?;
    tx.commit()?;
    Ok(
        json!({"phase":"cancelled","source_preserved":true,"source_readonly":false,"staged_copy_preserved":true,"staged_copy_private":true}),
    )
}

fn execute(config: &Config, job: &jobs::Job, owner: &str) -> Result<Value> {
    let payload: Payload =
        serde_json::from_value(job.payload.clone()).context("namespace-move-job-invalid")?;
    payload.prepared.request.validate()?;
    checked_id(&payload.prepared.move_id)?;
    if payload.v != 1
        || payload.namespace != payload.prepared.namespace
        || payload.prepared.v != 1
        || payload.prepared.domain != "namespace-move"
    {
        bail!("namespace-move-job-invalid");
    }
    {
        let conn = db::open_readonly(&config.db)?;
        job_owned(&conn, job, owner, &payload.prepared.user_id)?;
        authorize(&conn, config, &payload, true)?;
    }
    current_policy(config, &payload)?;
    // Share the namespace's root-owned native-operation lock. A snapshot,
    // quota mutation, receive, or another move cannot race this stage.
    let native_lock = native::registered_namespace_lock(&payload.namespace)?;
    current_policy(config, &payload)?;
    let source = payload.prepared.binding.source.inspect()?;
    let target = payload.prepared.binding.target.inspect()?;
    native::single_native_scope(&source)?;
    native::single_native_scope(&target)?;
    if native::checked_directory(&source.path)?.metadata()?.uid() != 0 {
        bail!("namespace-move-source-root-owner-required");
    }
    let move_fence = {
        let mut conn = db::open(&config.db)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        job_owned(&tx, job, owner, &payload.prepared.user_id)?;
        authorize(&tx, config, &payload, true)?;
        let row = move_record(&tx, &payload.prepared.move_id)?;
        record_matches_prepared(&row, &payload.prepared)?;
        assert_location_phase(&tx, config, &payload.prepared)?;
        if row.job_id.as_deref() != Some(job.id.as_str())
            || !phase_allowed(payload.prepared.request.operation, &row.phase)
            || !stable_identity(&row.source, &source)
            || !stable_identity(&row.target, &target)
        {
            bail!("namespace-move-job-state-changed");
        }
        let changed=tx.execute("UPDATE namespace_moves SET lease_owner=?,lease_until=?,lease_generation=lease_generation+1,updated=? WHERE id=? AND job_id=? AND lease_generation<9223372036854775807 AND (lease_owner IS NULL OR lease_until<=?)",params![owner,auth::now()+JOB_LEASE,auth::now(),row.id,job.id,auth::now()])?;
        if changed != 1 {
            bail!("namespace-move-job-busy");
        }
        let fence = tx.query_row(
            "SELECT lease_generation FROM namespace_moves WHERE id=?",
            params![row.id],
            |r| r.get::<_, i64>(0),
        )?;
        tx.commit()?;
        fence
    };
    let now = Instant::now();
    let execution = Execution {
        config,
        job,
        owner,
        payload: &payload,
        source,
        target,
        move_fence,
        native_lock: &native_lock,
        deadline: now + Duration::from_secs(payload.prepared.binding.deadline_seconds),
        next_check: Cell::new(now),
        next_heartbeat: Cell::new(now),
    };
    execution.tick()?;
    let result = match payload.prepared.request.operation {
        Operation::Copy => copy(&execution),
        Operation::Quiesce => quiesce(&execution),
        Operation::Commit => commit(&execution),
        Operation::Activate => activate(&execution, true),
        Operation::Cancel => cancel(&execution),
    }?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    execution.owned(&tx, false)?;
    tx.execute("UPDATE namespace_moves SET lease_owner=NULL,lease_until=NULL,last_error='',updated=? WHERE id=?",params![auth::now(),payload.prepared.move_id])?;
    if tx.execute("UPDATE core_jobs SET state='succeeded',result=?,last_error=NULL,owner=NULL,lease_expires=0,retry_at=0,updated=? WHERE id=? AND state='running' AND owner=? AND lease_fence=? AND lease_expires>?",params![result.to_string(),auth::now(),job.id,owner,job.fence,auth::now()])?!=1{bail!("namespace-move-job-lease-lost");}
    tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(?,'storage.move.stage-completed',?,?,?)",params![payload.prepared.user_id,payload.namespace,json!({"job_id":job.id,"move_id":payload.prepared.move_id,"operation":payload.prepared.request.operation,"result":result}).to_string(),auth::now()])?;
    tx.commit()?;
    crate::perf::job_succeeded();
    Ok(result)
}
pub(super) async fn run_one(config: &Config, owner: &str) -> Result<bool> {
    if unsafe { libc::geteuid() } != 0 {
        bail!("namespace-move-host-root-required");
    }
    let conn = db::open_readonly(&config.db)?;
    let ready: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_jobs WHERE kind=? AND state='queued' AND retry_at<=?)",
        params![KIND, auth::now()],
        |r| r.get(0),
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
    let cfg = config.clone();
    let claimed = job.clone();
    let identity = owner.to_owned();
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        execute(&cfg, &claimed, &identity)
    })
    .await
    .context("namespace-move-worker-join-failed")?;
    if let Err(error) = result {
        let code = error
            .to_string()
            .split(':')
            .next()
            .unwrap_or("namespace-move-failed")
            .chars()
            .take(128)
            .collect::<String>();
        if jobs::fail(config, &job, owner, &code)? != "lost" {
            let mut conn = db::open(&config.db)?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute("UPDATE namespace_moves SET lease_owner=NULL,lease_until=NULL,last_error=?,updated=? WHERE job_id=?",params![code,auth::now(),job.id])?;
            tx.execute("INSERT INTO audit_log(actor_id,action,path,detail,created) SELECT submitter_id,'storage.move.failed',json_extract(payload,'$.namespace'),?,? FROM core_jobs WHERE id=?",params![json!({"job_id":job.id,"error":code,"source_deleted":false,"automatic_rollback":false}).to_string(),auth::now(),job.id])?;
            tx.commit()?;
        }
    }
    Ok(true)
}
pub(super) fn recover_expired(config: &Config) -> Result<()> {
    let now = auth::now();
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("UPDATE core_jobs SET state='failed',last_error='namespace-move-interrupted-review-required',owner=NULL,lease_expires=0,updated=? WHERE kind=? AND state='running' AND lease_expires<=?",params![now,KIND,now])?;
    tx.execute("UPDATE namespace_moves SET lease_owner=NULL,lease_until=NULL,last_error='namespace-move-interrupted-review-required',updated=? WHERE lease_until<=? AND EXISTS(SELECT 1 FROM core_jobs j WHERE j.id=namespace_moves.job_id AND j.state IN ('failed','cancelled'))",params![now,now])?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "namespace_move_engine_tests.rs"]
mod tests;
