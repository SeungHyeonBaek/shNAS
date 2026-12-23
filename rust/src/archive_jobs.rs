//! Bounded archive preparation; no user file bytes are buffered in the browser.
//! Receipts are memory-only, session-scoped, cancellable, and expire automatically.
use crate::{auth, config::Config, documents, security, server::AppState};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode},
    response::Response,
};
use once_cell::sync::Lazy;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::File,
    os::fd::AsRawFd,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;
static JOBS: Lazy<Mutex<HashMap<String, Arc<Job>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static BUILD: Lazy<Arc<Semaphore>> = Lazy::new(|| Arc::new(Semaphore::new(1)));
const TTL: i64 = 15 * 60;
pub(crate) fn try_build() -> Result<tokio::sync::OwnedSemaphorePermit, tokio::sync::TryAcquireError> {
    Arc::clone(&BUILD).try_acquire_owned()
}
struct Job {
    id: String,
    key: String,
    owner: String,
    sid: String,
    scope: String,
    paths: Vec<String>,
    headers: HeaderMap,
    cap: String,
    expires: i64,
    cancel: AtomicBool,
    result: Mutex<JobResult>,
}
enum JobResult {
    Queued,
    Running,
    Ready(Arc<File>, u64, String),
    Failed(String),
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Create {
    v: u8,
    scope: String,
    paths: Vec<String>,
    idempotency_key: String,
}
fn missing() -> Response {
    auth::v2_error("archive-job-not-found", StatusCode::NOT_FOUND)
}
fn permitted(config: &Config, job: &Job) -> bool {
    if job.cancel.load(Ordering::Relaxed) || job.expires <= auth::now() {
        return false;
    }
    match auth::authenticate(config, &job.headers, false, true, "/api/v2/files/archive-jobs") {
        Ok(user) => user.id == job.owner && user.sid == job.sid && auth::scope_root(config, &user, &job.scope).is_ok(),
        Err(_) => false,
    }
}
fn dto(job: &Job) -> Value {
    let mut value = json!({"v":1,"id":job.id,"expires":job.expires});
    match &*job.result.lock().unwrap() {
        JobResult::Queued => value["state"] = json!("queued"),
        JobResult::Running => value["state"] = json!("running"),
        JobResult::Failed(code) => {
            value["state"] = json!("failed");
            value["error"] = json!(code);
        }
        JobResult::Ready(_, size, name) => {
            value["state"] = json!("ready");
            value["size"] = json!(size);
            value["name"] = json!(name);
            value["url"] = json!(format!("/d/a1.{}.{}", job.id, job.cap));
        }
    }
    value
}
pub(crate) async fn create(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Create>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/files/archive-jobs") {
        Ok(v) => v,
        Err(r) => return r,
    };
    if body.v != 1
        || body.paths.is_empty()
        || body.paths.len() > 2000
        || body.paths.iter().any(|p| p.is_empty() || p.len() > 4096)
        || body.idempotency_key.len() < 8
        || body.idempotency_key.len() > 128
    {
        return auth::v2_error("invalid-archive-job", StatusCode::BAD_REQUEST);
    }
    if auth::scope_root(&state.config, &user, &body.scope).is_err() {
        return auth::v2_error("forbidden", StatusCode::FORBIDDEN);
    }
    let (job, permit) = {
        let mut all = JOBS.lock().unwrap();
        let now = auth::now();
        all.retain(|_, j| {
            let keep = j.expires > now;
            if !keep {
                j.cancel.store(true, Ordering::Relaxed);
            }
            keep
        });
        if let Some(existing) =
            all.values().find(|j| j.owner == user.id && j.sid == user.sid && j.key == body.idempotency_key)
        {
            if existing.scope != body.scope || existing.paths != body.paths {
                return auth::v2_error("archive-idempotency-conflict", StatusCode::CONFLICT);
            }
            return auth::v2_ok(dto(existing));
        }
        if all.len() >= 4
            || all.values().filter(|j| j.owner == user.id && (!user.guest || j.sid == user.sid)).count() >= 2
        {
            return auth::v2_error("archive-capacity-exceeded", StatusCode::TOO_MANY_REQUESTS);
        }
        let permit = match try_build() {
            Ok(p) => p,
            Err(_) => return auth::v2_error("archive-capacity-exceeded", StatusCode::TOO_MANY_REQUESTS),
        };
        let job = Arc::new(Job {
            id: security::random_token(24),
            key: body.idempotency_key,
            owner: user.id.clone(),
            sid: user.sid.clone(),
            scope: body.scope,
            paths: body.paths,
            headers,
            cap: security::random_token(32),
            expires: now + TTL,
            cancel: AtomicBool::new(false),
            result: Mutex::new(JobResult::Queued),
        });
        all.insert(job.id.clone(), Arc::clone(&job));
        (job, permit)
    };
    let config = Arc::clone(&state.config);
    let work = Arc::clone(&job);
    tokio::spawn(async move {
        // Permit is acquired before task creation: cancellations cannot accumulate an unbounded task queue.
        if !permitted(&config, &work) {
            work.cancel.store(true, Ordering::Relaxed);
            return;
        }
        *work.result.lock().unwrap() = JobResult::Running;
        let builder = Arc::clone(&work);
        let cfg = Arc::clone(&config);
        let result = tokio::task::spawn_blocking(move || {
            documents::archive_bundle_cancellable(&cfg, &user, &builder.scope, &builder.paths, Some(&builder.cancel))
        })
        .await;
        drop(permit);
        if !permitted(&config, &work) {
            return;
        }
        let next = match result {
            Ok(Ok((file, size, name))) => JobResult::Ready(Arc::new(file), size, name),
            Ok(Err(e)) => {
                let message = e.to_string();
                let code = if message.starts_with("archive-") || message.starts_with("invalid-archive") {
                    message.split(':').next().unwrap_or("archive-failed").to_owned()
                } else {
                    "archive-failed".to_owned()
                };
                JobResult::Failed(code)
            }
            Err(_) => JobResult::Failed("archive-failed".into()),
        };
        *work.result.lock().unwrap() = next;
    });
    let id = job.id.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(TTL as u64 + 1)).await;
        if let Some(job) = JOBS.lock().unwrap().remove(&id) {
            job.cancel.store(true, Ordering::Relaxed);
        }
    });
    auth::v2_json(StatusCode::ACCEPTED, dto(&job))
}
pub(crate) async fn lookup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/files/archive-jobs") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(key) = query.get("key").filter(|k| k.len() >= 8 && k.len() <= 128) else {
        return auth::v2_error("invalid-archive-key", StatusCode::BAD_REQUEST);
    };
    let job = JOBS.lock().unwrap().values().find(|j| j.owner == user.id && j.sid == user.sid && j.key == *key).cloned();
    match job {
        Some(j) if permitted(&state.config, &j) => auth::v2_ok(json!({"v":1,"found":true,"job":dto(&j)})),
        _ => auth::v2_ok(json!({"v":1,"found":false})),
    }
}
pub(crate) async fn status(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    let deleting = method == Method::DELETE;
    let user = match auth::authenticate(&state.config, &headers, deleting, true, "/api/v2/files/archive-jobs") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let job = JOBS.lock().unwrap().get(&id).cloned();
    let Some(job) = job else { return missing() };
    if job.owner != user.id || job.sid != user.sid || !permitted(&state.config, &job) {
        return missing();
    }
    if deleting {
        job.cancel.store(true, Ordering::Relaxed);
        JOBS.lock().unwrap().remove(&id);
        return auth::v2_ok(json!({"v":1,"id":id,"state":"cancelled"}));
    }
    auth::v2_ok(dto(&job))
}
pub(crate) async fn download(config: &Config, token: &str, headers: &HeaderMap, method: &Method) -> Response {
    let parts = token.split('.').collect::<Vec<_>>();
    if parts.len() != 3 || parts[0] != "a1" || token.len() > 256 {
        return missing();
    }
    let job = JOBS.lock().unwrap().get(parts[1]).cloned();
    let Some(job) = job else { return missing() };
    if !bool::from(job.cap.as_bytes().ct_eq(parts[2].as_bytes())) || !permitted(config, &job) {
        return missing();
    }
    let ready = {
        let result = job.result.lock().unwrap();
        if let JobResult::Ready(file, _, name) = &*result { Some((Arc::clone(file), name.clone())) } else { None }
    };
    let Some((file, name)) = ready else { return auth::v2_error("archive-not-ready", StatusCode::CONFLICT) };
    // Reopen our own descriptor for an independent file offset. try_clone/dup alone
    // would share offsets and corrupt concurrent range downloads of the same ZIP.
    let path = format!("/proc/self/fd/{}", file.as_raw_fd());
    let independent = match File::open(path) {
        Ok(v) => v,
        Err(_) => return missing(),
    };
    let mut response =
        crate::http_file::serve_opened(independent, &name, headers, method, Some("application/zip"), None, None).await;
    if let Some(value) = response
        .headers()
        .get("content-disposition")
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.replacen("inline;", "attachment;", 1).parse().ok())
    {
        response.headers_mut().insert("content-disposition", value);
    }
    response
}
