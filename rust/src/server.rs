use crate::{
    albums, auth, backup, comments, config::Config, control, db, documents, editors, federation, federation_open,
    files, http_clients, ldap, lifecycle, media, mutations, names, oidc, passkeys, paths, pdf_tools, perf,
    photo_library, pimdav, retention, scheduler, security, shares, snapshots, sync_catalog, sync_enrollment,
    sync_tokens, uploads, vault,
};
use anyhow::{Context, Result, bail};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{ConnectInfo, Path as AxumPath, Query, State},
    http::{HeaderMap, HeaderValue, Method, Request, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, delete, get, post, put},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    net::SocketAddr,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};
use subtle::ConstantTimeEq;
use tokio::fs as tokio_fs;
use tokio::io::AsyncWriteExt;
use tokio::time::{self, Duration};
use tokio_util::io::ReaderStream;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
}

fn field_str<'a>(value: &'a Value, key: &str, default: &'a str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or(default)
}

fn guest_file_password_header(headers: &HeaderMap) -> Result<Option<&str>> {
    match headers.get("x-shnas-guest-file-password") {
        Some(value) => value.to_str().map(Some).map_err(|_| anyhow::anyhow!("guest-file-password-invalid")),
        None => Ok(None),
    }
}

fn api_error(error: anyhow::Error) -> Response {
    if error.to_string().starts_with("antivirus-") || error.to_string().starts_with("public-upload-") {
        return crate::public_files::error_response(error);
    }
    if let Some(io) = error.downcast_ref::<std::io::Error>() {
        return match io.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
                auth::v2_error("not-found", StatusCode::NOT_FOUND)
            }
            std::io::ErrorKind::AlreadyExists => auth::v2_error("destination-exists", StatusCode::CONFLICT),
            std::io::ErrorKind::PermissionDenied => auth::v2_error("forbidden", StatusCode::FORBIDDEN),
            _ => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
        };
    }
    if mutations::is_exists_error(&error) {
        return auth::v2_error("destination-exists", StatusCode::CONFLICT);
    }
    let code = error.to_string();
    let (status, public) = match code.as_str() {
        "namespace-move-write-barrier" => (StatusCode::LOCKED, code.as_str()),
        "namespace-location-changed" | "namespace-move-retention-active" => (StatusCode::CONFLICT, code.as_str()),
        "namespace-move-activating"
        | "namespace-location-identity-changed"
        | "namespace-location-authentication-failed" => (StatusCode::SERVICE_UNAVAILABLE, code.as_str()),
        "destination-exists" => (StatusCode::CONFLICT, "destination-exists"),
        "invalid-destination" => (StatusCode::CONFLICT, "invalid-destination"),
        "shared-owner-required" => (StatusCode::FORBIDDEN, "shared-owner-required"),
        "guest-scope-forbidden" => (StatusCode::FORBIDDEN, "guest-scope-forbidden"),
        "links-not-allowed" => (StatusCode::FORBIDDEN, "links-not-allowed"),
        "link-password-required" | "link-expiry-required" => (StatusCode::BAD_REQUEST, code.as_str()),
        "guest-folder-forbidden" => (StatusCode::FORBIDDEN, "guest-folder-forbidden"),
        "forbidden" | "account-not-active" => (StatusCode::FORBIDDEN, "forbidden"),
        "oidc-disabled" => (StatusCode::FORBIDDEN, "oidc-disabled"),
        "oidc-link-user-missing" | "oidc-link-not-found" => (StatusCode::NOT_FOUND, code.as_str()),
        "oidc-identity-link-conflict" | "oidc-identity-already-linked" => (StatusCode::CONFLICT, code.as_str()),
        "oidc-subject-invalid" => (StatusCode::BAD_REQUEST, "oidc-subject-invalid"),
        "oidc-state-capacity" => (StatusCode::SERVICE_UNAVAILABLE, "oidc-busy"),
        "ldap-disabled" => (StatusCode::FORBIDDEN, "ldap-disabled"),
        "ldap-link-user-missing" | "ldap-link-not-found" => (StatusCode::NOT_FOUND, code.as_str()),
        "ldap-identity-link-conflict" | "ldap-identity-already-linked" => (StatusCode::CONFLICT, code.as_str()),
        "ldap-required-group-missing" => (StatusCode::FORBIDDEN, "ldap-required-group-missing"),
        "ldap-unavailable" => (StatusCode::SERVICE_UNAVAILABLE, "ldap-unavailable"),
        "pim-disabled" => (StatusCode::FORBIDDEN, "pim-disabled"),
        "pim-collection-not-found" | "pim-object-not-found" => (StatusCode::NOT_FOUND, code.as_str()),
        "pim-collection-conflict" | "pim-uid-conflict" | "pim-default-collection-protected" => {
            (StatusCode::CONFLICT, code.as_str())
        }
        "pim-result-limit" => (StatusCode::INSUFFICIENT_STORAGE, "pim-result-limit"),
        value if value.starts_with("invalid-pim-") || value == "pim-kind-mismatch" => {
            (StatusCode::BAD_REQUEST, code.as_str())
        }
        "invalid-sync-token-scope"
        | "sync-enrollment-scope-mismatch"
        | "invalid-sync-token-dto"
        | "invalid-sync-token-name"
        | "invalid-sync-token-ttl" => (StatusCode::BAD_REQUEST, code.as_str()),
        "sync-token-forbidden" | "sync-token-scope-forbidden" => (StatusCode::FORBIDDEN, code.as_str()),
        "sync-token-invalid" => (StatusCode::UNAUTHORIZED, "sync-token-invalid"),
        "sync-token-not-found" => (StatusCode::NOT_FOUND, "sync-token-not-found"),
        "sync-token-capacity" => (StatusCode::CONFLICT, "sync-token-capacity"),
        "invalid-sync-enrollment-dto" | "invalid-sync-enrollment-secret" => {
            (StatusCode::BAD_REQUEST, "invalid-sync-enrollment-request")
        }
        "sync-enrollment-not-found" => (StatusCode::NOT_FOUND, "sync-enrollment-not-found"),
        "sync-enrollment-not-pending" => (StatusCode::CONFLICT, "sync-enrollment-not-pending"),
        "sync-enrollment-forbidden" => (StatusCode::FORBIDDEN, "sync-enrollment-forbidden"),
        "sync-enrollment-rate-limited" | "sync-enrollment-slow-down" => (StatusCode::TOO_MANY_REQUESTS, code.as_str()),
        "sync-enrollment-busy" | "sync-enrollment-rate-unavailable" => {
            (StatusCode::SERVICE_UNAVAILABLE, "sync-enrollment-busy")
        }
        "sync-enrollment-expired" => (StatusCode::GONE, "sync-enrollment-expired"),
        "sync-enrollment-invalid" => (StatusCode::UNAUTHORIZED, "sync-enrollment-invalid"),
        "storage-space-low" => (StatusCode::INSUFFICIENT_STORAGE, "storage-space-low"),
        "storage-capacity-unavailable" | "quota-source-unavailable" | "quota-scan-failed" | "quota-stat-failed" => {
            (StatusCode::SERVICE_UNAVAILABLE, "storage-unavailable")
        }
        "quota-exceeded" => (StatusCode::INSUFFICIENT_STORAGE, "quota-exceeded"),
        "appliance-quota-exceeded" => (StatusCode::INSUFFICIENT_STORAGE, "appliance-quota-exceeded"),
        "folder-quota-exceeded" => (StatusCode::INSUFFICIENT_STORAGE, "folder-quota-exceeded"),
        "group-quota-exceeded" => (StatusCode::INSUFFICIENT_STORAGE, "group-quota-exceeded"),
        "shared-quota-exceeded" => (StatusCode::INSUFFICIENT_STORAGE, "shared-quota-exceeded"),
        "not-found" | "user-not-found" => (StatusCode::NOT_FOUND, "not-found"),
        "scope-root-mutation-forbidden" => (StatusCode::BAD_REQUEST, "scope-root-mutation-forbidden"),
        "symlink-copy-forbidden" | "symlink-mutation-forbidden" => (StatusCode::BAD_REQUEST, "invalid-path"),
        "version-file-required" => (StatusCode::BAD_REQUEST, "version-file-required"),
        "feature-disabled" => (StatusCode::FORBIDDEN, "feature-disabled"),
        "upload-session-not-found" => (StatusCode::NOT_FOUND, "upload-session-not-found"),
        "upload-capacity-exceeded" => (StatusCode::TOO_MANY_REQUESTS, "upload-capacity-exceeded"),
        "upload-session-not-ready" => (StatusCode::CONFLICT, "upload-session-not-ready"),
        "invalid-resumable-dto" => (StatusCode::BAD_REQUEST, "invalid-resumable-dto"),
        "invalid-guest-file-password" => (StatusCode::BAD_REQUEST, "invalid-guest-file-password"),
        "invalid-media-sha256" | "invalid-media-captured-at" | "invalid-media-mime" | "unsupported-media" => {
            (StatusCode::BAD_REQUEST, "invalid-media-metadata")
        }
        "media-hash-mismatch" => (StatusCode::BAD_REQUEST, "media-hash-mismatch"),
        "invalid-upload-conflicts-dto" => (StatusCode::BAD_REQUEST, "invalid-upload-conflicts-dto"),
        "upload-conflicts-too-many" => (StatusCode::PAYLOAD_TOO_LARGE, "upload-conflicts-too-many"),
        "invalid-upload-part-size" => (StatusCode::BAD_REQUEST, "invalid-upload-part-size"),
        "invalid-shared-ttl" => (StatusCode::BAD_REQUEST, "invalid-shared-ttl"),
        "idempotency-conflict" => (StatusCode::CONFLICT, "idempotency-conflict"),
        "upload-destination-busy" => (StatusCode::CONFLICT, "upload-destination-busy"),
        "invalid-content-range" | "invalid-content-length" => (StatusCode::BAD_REQUEST, "invalid-content-range"),
        "content-range-conflict" => (StatusCode::CONFLICT, "invalid-content-range"),
        "parallel-upload-disabled" => (StatusCode::CONFLICT, "parallel-upload-disabled"),
        "invalid-upload-part" => (StatusCode::BAD_REQUEST, "invalid-upload-part"),
        "upload-part-busy" => (StatusCode::CONFLICT, "upload-part-busy"),
        "upload-lease-conflict" => (StatusCode::CONFLICT, "upload-lease-conflict"),
        "upload-offset-conflict" => (StatusCode::CONFLICT, "upload-offset-conflict"),
        "incomplete-upload" => (StatusCode::CONFLICT, "incomplete-upload"),
        "upload-destination-contended" => (StatusCode::CONFLICT, "upload-destination-contended"),
        "upload-state-conflict" => (StatusCode::CONFLICT, "upload-state-conflict"),
        "sync-revision-conflict" => (StatusCode::CONFLICT, "sync-revision-conflict"),
        "sync-replacement-busy"
        | "sync-replacement-pending"
        | "sync-replacement-filesystem-unsupported"
        | "sync-replacement-lease-lost"
        | "sync-replacement-incoming-changed" => (StatusCode::CONFLICT, code.as_str()),
        "sync-replacement-recovery-failed" | "sync-replacement-not-preserved" => {
            (StatusCode::SERVICE_UNAVAILABLE, code.as_str())
        }
        value if value.starts_with("sync-replacement-") => (StatusCode::INTERNAL_SERVER_ERROR, "internal-error"),
        "sync-resync-required" => (StatusCode::CONFLICT, "sync-resync-required"),
        "sync-file-not-found" => (StatusCode::NOT_FOUND, "sync-file-not-found"),
        "sync-scope-forbidden" | "sync-home-only" => (StatusCode::FORBIDDEN, code.as_str()),
        "sync-protocol-upgrade-required" => (StatusCode::CONFLICT, "sync-protocol-upgrade-required"),
        "sync-catalog-building" | "sync-catalog-identity-conflict" => {
            (StatusCode::SERVICE_UNAVAILABLE, "sync-catalog-building")
        }
        "sync-bootstrap-capacity" => (StatusCode::TOO_MANY_REQUESTS, "sync-bootstrap-capacity"),
        "invalid-sync-request" | "invalid-sync-cursor" | "invalid-sync-path" => {
            (StatusCode::BAD_REQUEST, "invalid-sync-request")
        }
        "invalid-sync-destination" => (StatusCode::CONFLICT, "invalid-sync-destination"),
        "guest-file-password-required" => (StatusCode::FORBIDDEN, "guest-file-password-required"),
        "guest-file-password-invalid" => (StatusCode::FORBIDDEN, "guest-file-password-invalid"),
        "guest-file-throttled" => (StatusCode::TOO_MANY_REQUESTS, "guest-file-throttled"),
        "upload-too-large" => (StatusCode::PAYLOAD_TOO_LARGE, "upload-too-large"),
        "share-target-required" => (StatusCode::BAD_REQUEST, "share-target-required"),
        "invalid-expiry" => (StatusCode::BAD_REQUEST, "invalid-expiry"),
        "invalid-share-policy" => (StatusCode::BAD_REQUEST, "invalid-share-policy"),
        "invalid-name" | "invalid-path" | "path-outside-root" => (StatusCode::BAD_REQUEST, "invalid-path"),
        _ => (StatusCode::BAD_REQUEST, "operation-failed"),
    };
    auth::v2_error(public, status)
}

async fn recovery_write_gate(State(state): State<AppState>, req: Request<Body>, next: Next) -> Response {
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !safe && lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    next.run(req).await
}

async fn performance_observer(req: Request<Body>, next: Next) -> Response {
    let method = req.method().as_str().to_owned();
    let path = req.uri().path().to_owned();
    let started = std::time::Instant::now();
    let response = next.run(req).await;
    perf::route_observe(&method, &path, response.status().as_u16(), started.elapsed());
    response
}

/// `release` repeats the version: installed Android apps take a server without it for something else.
async fn health(State(state): State<AppState>) -> Response {
    let recovery = lifecycle::status(&state.config);
    let ro = recovery["read_only"].as_bool().unwrap_or(true);
    let mut response=(StatusCode::OK,Json(json!({"status":if ro{"read_only"}else{"ok"},"version":env!("CARGO_PKG_VERSION"),"release":env!("CARGO_PKG_VERSION"),"sqlite":rusqlite::version(),"recovery":recovery}))).into_response();
    auth::apply_common_headers(response.headers_mut());
    response
}

async fn admin_recovery_evidence(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = require_admin(&state.config, &headers, false, "/api/v2/admin/recovery-evidence") {
        return response;
    }
    static SLOTS: std::sync::LazyLock<tokio::sync::Semaphore> =
        std::sync::LazyLock::new(|| tokio::sync::Semaphore::new(2));
    let Ok(permit) = SLOTS.try_acquire() else {
        return auth::v2_error("recovery-evidence-busy", StatusCode::SERVICE_UNAVAILABLE);
    };
    let config = state.config.clone();
    match tokio::task::spawn_blocking(move || {
        let _permit = permit;
        crate::recovery_evidence::report(&config)
    })
    .await
    {
        Ok(Ok(value)) => auth::v2_ok(value),
        _ => auth::v2_error("recovery-evidence-unavailable", StatusCode::SERVICE_UNAVAILABLE),
    }
}

fn source_build() -> bool {
    std::env::var("NAS_SOURCE_BUILD").is_ok_and(|value| value == "1")
}
async fn system_update_view(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = require_admin(&state.config, &headers, false, "/api/v2/admin/system-update") {
        return response;
    }
    auth::v2_ok(crate::system_update::view(&state.config.root, source_build()))
}
async fn system_update_request(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/system-update") {
        Ok(value) => value,
        Err(response) => return response,
    };
    match crate::system_update::request(&state.config.root, &state.config.db, &user.id, &body, source_build()) {
        Ok(value) => auth::v2_json(StatusCode::ACCEPTED, value),
        Err(error) => crate::system_update::failure(&error),
    }
}

async fn components_view(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = require_admin(&state.config, &headers, false, "/api/v2/admin/components") {
        return response;
    }
    auth::v2_ok(crate::components::view(&state.config, source_build()))
}
async fn components_request(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/components") {
        Ok(value) => value,
        Err(response) => return response,
    };
    match crate::components::request(&state.config, &user.id, &body, source_build()) {
        Ok(value) => auth::v2_json(StatusCode::ACCEPTED, value),
        Err(error) => crate::system_update::failure(&error),
    }
}

async fn admin_readiness(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = require_admin(&state.config, &headers, false, "/api/v2/admin/readiness") {
        return response;
    }
    let config = state.config.clone();
    match tokio::task::spawn_blocking(move || crate::operations::readiness(&config)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        _ => auth::v2_error("readiness-unavailable", StatusCode::SERVICE_UNAVAILABLE),
    }
}

async fn guest_login_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    auth::bounded_auth(move || auth::guest_login(&state.config, peer, &headers)).await
}
async fn login(
    State(state): State<AppState>,
    connect: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Result<Json<auth::LoginRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    let body = match body {
        Ok(value) => value,
        Err(_) => return auth::v2_error("invalid-login-request", StatusCode::BAD_REQUEST),
    };
    auth::login(state.config, connect, headers, body).await
}

/// Asked before signing in, so that the page offers a passkey only where one can work. The start of a
/// sign-in tells everybody the same address.
async fn passkey_config() -> Response {
    auth::v2_ok(json!({"v":1,"origin":passkeys::usable_origin()}))
}
async fn passkey_register_start(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    let config = Arc::clone(&state.config);
    auth::bounded_auth(move || Ok(passkeys::registration_start(&config, &headers))).await
}
async fn passkey_register_finish(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    let config = Arc::clone(&state.config);
    auth::bounded_auth(move || Ok(passkeys::registration_finish(&config, &headers, &body))).await
}
async fn passkey_auth_start(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    let config = Arc::clone(&state.config);
    auth::bounded_auth(move || Ok(passkeys::authentication_start(&config, peer, &headers, &body))).await
}
async fn passkey_auth_finish(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    let config = Arc::clone(&state.config);
    auth::bounded_auth(move || Ok(passkeys::authentication_finish(&config, peer, &headers, &body))).await
}

async fn passkey_reauth_start(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    let config = Arc::clone(&state.config);
    auth::bounded_auth(move || Ok(passkeys::reauthentication_start(&config, peer, &headers, &body))).await
}
async fn passkey_reauth_finish(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    let config = Arc::clone(&state.config);
    auth::bounded_auth(move || Ok(passkeys::reauthentication_finish(&config, peer, &headers, &body))).await
}

async fn me(State(state): State<AppState>, headers: HeaderMap) -> Response {
    match auth::authenticate(&state.config, &headers, false, false, "/api/v2/me") {
        Ok(user) => {
            let config = Arc::clone(&state.config);
            match tokio::task::spawn_blocking(move || files::capabilities_me(&config, &user)).await {
                Ok(Ok(value)) => auth::v2_ok(value),
                Ok(Err(_)) | Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
            }
        }
        Err(response) => response,
    }
}

async fn capabilities(State(state): State<AppState>) -> Response {
    match auth::capabilities(&state.config) {
        Ok(value) => auth::v2_ok(value),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn oidc_config_handler(State(state): State<AppState>) -> Response {
    auth::v2_ok(oidc::public_config(&state.config))
}
async fn oidc_start_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    let remember = match query.get("remember").map(String::as_str) {
        None | Some("0" | "false") => false,
        Some("1" | "true") => true,
        _ => return auth::v2_error("invalid-oidc-request", StatusCode::BAD_REQUEST),
    };
    let ip = auth::remote_ip(peer, &headers, &state.config);
    match oidc::start(Arc::clone(&state.config), remember, ip).await {
        Ok(response) => response,
        Err(error) => {
            let code = error.to_string();
            if code == "oidc-rate-limited" {
                return auth::v2_error("oidc-rate-limited", StatusCode::TOO_MANY_REQUESTS);
            }
            if code == "oidc-busy" || code == "oidc-state-capacity" {
                return auth::v2_error("oidc-busy", StatusCode::SERVICE_UNAVAILABLE);
            }
            eprintln!("oidc start failed: {error:#}");
            auth::v2_error("oidc-start-failed", StatusCode::BAD_GATEWAY)
        }
    }
}
async fn oidc_callback_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    oidc::callback(Arc::clone(&state.config), headers, query).await
}
async fn oidc_link_start_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, false, "/api/v2/oidc/link/start") {
        Ok(value) => value,
        Err(response) => return response,
    };
    match oidc::link_start(Arc::clone(&state.config), &user).await {
        Ok(response) => response,
        Err(error) => api_error(error),
    }
}
async fn oidc_status_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, false, "/api/v2/oidc/status") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || oidc::status(&config, &user)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn oidc_admin_overview_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let _admin = match require_admin(&state.config, &headers, false, "/api/v2/admin/oidc") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || oidc::admin_overview(&config)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn oidc_admin_link_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let admin = match require_admin(&state.config, &headers, true, "/api/v2/admin/oidc/links") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let Some(object) = body.as_object() else { return auth::v2_error("invalid-oidc-request", StatusCode::BAD_REQUEST) };
    if object.len() != 3 || body.get("v").and_then(Value::as_i64) != Some(1) {
        return auth::v2_error("invalid-oidc-request", StatusCode::BAD_REQUEST);
    }
    let Some(user_id) = body
        .get("user_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 64)
        .map(ToOwned::to_owned)
    else {
        return auth::v2_error("invalid-oidc-request", StatusCode::BAD_REQUEST);
    };
    let Some(subject) = body
        .get("subject")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 255)
        .map(ToOwned::to_owned)
    else {
        return auth::v2_error("invalid-oidc-request", StatusCode::BAD_REQUEST);
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || oidc::admin_link(&config, &admin, &user_id, &subject)).await {
        Ok(Ok(value)) => auth::v2_json(StatusCode::CREATED, value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn oidc_admin_unlink_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(user_id): AxumPath<String>,
) -> Response {
    let admin = match require_admin(&state.config, &headers, true, "/api/v2/admin/oidc/links") {
        Ok(value) => value,
        Err(response) => return response,
    };
    if user_id.is_empty() || user_id.len() > 64 {
        return auth::v2_error("invalid-oidc-request", StatusCode::BAD_REQUEST);
    }
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || oidc::admin_unlink(&config, &admin, &user_id)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn ldap_config_handler(State(state): State<AppState>) -> Response {
    auth::v2_ok(ldap::public_config(&state.config))
}
async fn ldap_login_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Result<Json<ldap::LoginRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    if state.config.ldap.is_none() {
        return auth::v2_error("ldap-disabled", StatusCode::FORBIDDEN);
    }
    let Json(body) = match body {
        Ok(value) => value,
        Err(_) => return auth::v2_error("invalid-login-request", StatusCode::BAD_REQUEST),
    };
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    ldap::login(Arc::clone(&state.config), peer, headers, body).await
}
async fn ldap_link_handler(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, false, "/api/v2/ldap/link") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let Some(object) = body.as_object() else { return auth::v2_error("invalid-ldap-request", StatusCode::BAD_REQUEST) };
    if object.len() != 3 || body.get("v").and_then(Value::as_i64) != Some(1) {
        return auth::v2_error("invalid-ldap-request", StatusCode::BAD_REQUEST);
    }
    let Some(username) = body
        .get("username")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 256)
        .map(ToOwned::to_owned)
    else {
        return auth::v2_error("invalid-ldap-request", StatusCode::BAD_REQUEST);
    };
    let Some(password) = body
        .get("password")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 4096)
        .map(ToOwned::to_owned)
    else {
        return auth::v2_error("invalid-ldap-request", StatusCode::BAD_REQUEST);
    };
    match auth::security_budget(&state.config, "ldap-link", &user.id, 10, 300) {
        Ok(true) => {}
        Ok(false) => return auth::v2_error("too-many-requests", StatusCode::TOO_MANY_REQUESTS),
        Err(error) => return api_error(error),
    }
    match ldap::link(Arc::clone(&state.config), &user, &username, &password).await {
        Ok(value) => auth::v2_json(StatusCode::CREATED, value),
        Err(error) => {
            let code = error.to_string();
            if code == "ldap-invalid-credentials" {
                auth::v2_error("invalid-credentials", StatusCode::UNAUTHORIZED)
            } else {
                api_error(error)
            }
        }
    }
}
async fn ldap_status_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, false, "/api/v2/ldap/status") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || ldap::status(&config, &user)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn ldap_admin_overview_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let _admin = match require_admin(&state.config, &headers, false, "/api/v2/admin/ldap") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || ldap::admin_overview(&config)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn ldap_admin_link_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let admin = match require_admin(&state.config, &headers, true, "/api/v2/admin/ldap/links") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let Some(object) = body.as_object() else { return auth::v2_error("invalid-ldap-request", StatusCode::BAD_REQUEST) };
    if object.len() != 3 || body.get("v").and_then(Value::as_i64) != Some(1) {
        return auth::v2_error("invalid-ldap-request", StatusCode::BAD_REQUEST);
    }
    let Some(user_id) = body
        .get("user_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 64)
        .map(ToOwned::to_owned)
    else {
        return auth::v2_error("invalid-ldap-request", StatusCode::BAD_REQUEST);
    };
    let Some(directory_username) = body
        .get("directory_username")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 256)
        .map(ToOwned::to_owned)
    else {
        return auth::v2_error("invalid-ldap-request", StatusCode::BAD_REQUEST);
    };
    match ldap::admin_link(Arc::clone(&state.config), &admin, &user_id, &directory_username).await {
        Ok(value) => auth::v2_json(StatusCode::CREATED, value),
        Err(error) => api_error(error),
    }
}
async fn ldap_admin_unlink_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(user_id): AxumPath<String>,
) -> Response {
    let admin = match require_admin(&state.config, &headers, true, "/api/v2/admin/ldap/links") {
        Ok(value) => value,
        Err(response) => return response,
    };
    if user_id.is_empty() || user_id.len() > 64 {
        return auth::v2_error("invalid-ldap-request", StatusCode::BAD_REQUEST);
    }
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || ldap::admin_unlink(&config, &admin, &user_id)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn files_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/files/list") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let scope = query.get("scope").cloned().unwrap_or_else(|| "home".into());
    let path = query.get("path").cloned().unwrap_or_default();
    let paged = query.get("paged").is_some_and(|value| value == "1");
    let cursor = query.get("cursor").map(String::as_str).unwrap_or("");
    let limit = query.get("limit").and_then(|value| value.parse().ok()).unwrap_or(300);
    let sort = query.get("sort").map(String::as_str).unwrap_or("name").to_owned();
    let ascending = !matches!(query.get("ascending").map(String::as_str), Some("0" | "false" | "desc"));
    let cursor = cursor.to_owned();
    // Directory enumeration and per-entry metadata are synchronous filesystem
    // work. Keep a large folder scan from occupying an async request thread and
    // delaying unrelated uploads, notifications, or media requests.
    let config = state.config.clone();
    let result = tokio::task::spawn_blocking(move || {
        let mut listing =
            files::list_directory(&config, &user, &scope, &path, &cursor, limit, &sort, ascending, paged)?;
        if scope == "shared"
            && let Some(items) = listing["items"].as_array_mut()
        {
            retention::add_dates(&config, items)?;
        }
        Ok::<_, anyhow::Error>(listing)
    })
    .await;
    match result {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => {
            let code = error.to_string();
            let status = if code == "catalog-busy" {
                StatusCode::SERVICE_UNAVAILABLE
            } else if code.contains("cursor")
                || code.contains("path")
                || code.contains("sort")
                || code.contains("pagination-required")
            {
                StatusCode::BAD_REQUEST
            } else if code.contains("forbidden") || code.contains("scope") {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::NOT_FOUND
            };
            auth::v2_error(&code, status)
        }
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

fn webdav_proxy_error(status: StatusCode) -> Response {
    let body = if status.is_server_error() { "WebDAV proxy unavailable\n" } else { "Invalid WebDAV request\n" };
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert("content-type", HeaderValue::from_static("text/plain; charset=utf-8"));
    response.headers_mut().insert("cache-control", HeaderValue::from_static("no-store"));
    response.headers_mut().insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    response
}

/// Of the whole request, with a file that may be large and a line that may be slow.
const LONGEST_TRANSFER: std::time::Duration = std::time::Duration::from_secs(24 * 3600);
async fn webdav_proxy(method: Method, uri: Uri, headers: HeaderMap, body: Body) -> Response {
    // Two lengths for one body would let each side of the proxy read another request.
    if headers.contains_key("transfer-encoding") && headers.contains_key("content-length") {
        return webdav_proxy_error(StatusCode::BAD_REQUEST);
    }
    if let Some(raw) = headers.get("content-length").and_then(|v| v.to_str().ok()) {
        if raw.parse::<u64>().is_err() {
            return webdav_proxy_error(StatusCode::BAD_REQUEST);
        }
    }
    let raw_target = std::env::var("NAS_DAV_PROXY_URL").unwrap_or_else(|_| "http://webdav:8081".into());
    let Ok(target) = url::Url::parse(&raw_target) else { return webdav_proxy_error(StatusCode::BAD_GATEWAY) };
    if !matches!(target.scheme(), "http" | "https")
        || target.host_str().is_none()
        || !matches!(target.path(), "" | "/")
        || target.query().is_some()
        || target.fragment().is_some()
    {
        return webdav_proxy_error(StatusCode::BAD_GATEWAY);
    }
    let suffix = uri.path_and_query().map(|v| v.as_str()).unwrap_or(uri.path());
    let endpoint = format!("{}{}", raw_target.trim_end_matches('/'), suffix);
    let client = http_clients::webdav();
    let mut request = client.request(method.clone(), endpoint).timeout(LONGEST_TRANSFER);
    let host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty())
        .or_else(|| target.host_str())
        .unwrap_or("webdav");
    request = request.header("host", host).header("x-forwarded-proto", "https").header("x-forwarded-host", host);
    const FORWARD: &[&str] = &[
        "authorization",
        "depth",
        "destination",
        "if",
        "if-match",
        "if-none-match",
        "lock-token",
        "overwrite",
        "timeout",
        "content-type",
        "content-length",
        "user-agent",
        "accept",
        "accept-language",
        "translate",
        "brief",
        "content-range",
        "x-expected-entity-length",
        "x-oc-mtime",
        "range",
        "if-range",
    ];
    for name in FORWARD {
        for value in headers.get_all(*name).iter() {
            request = request.header(*name, value.clone())
        }
    }
    if method != Method::GET && method != Method::HEAD && method != Method::OPTIONS
        || headers.get("content-length").and_then(|v| v.to_str().ok()).is_some_and(|v| v != "0")
    {
        request = request.body(reqwest::Body::wrap_stream(http_body_util::BodyExt::into_data_stream(body)));
    }
    let backend = match request.send().await {
        Ok(v) => v,
        Err(_) => return webdav_proxy_error(StatusCode::BAD_GATEWAY),
    };
    let status = backend.status();
    let backend_headers = backend.headers().clone();
    let response_body = if method == Method::HEAD { Body::empty() } else { Body::from_stream(backend.bytes_stream()) };
    let mut response = Response::new(response_body);
    *response.status_mut() = status;
    const HOP: &[&str] = &[
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
        "server",
        "date",
    ];
    for (name, value) in backend_headers.iter() {
        if !HOP.contains(&name.as_str()) {
            response.headers_mut().append(name, value.clone());
        }
    }
    if !response.headers().contains_key("cache-control") {
        response.headers_mut().insert("cache-control", HeaderValue::from_static("private, no-store"));
    }
    if !response.headers().contains_key("vary") {
        response.headers_mut().insert("vary", HeaderValue::from_static("Authorization"));
    }
    if !response.headers().contains_key("x-content-type-options") {
        response.headers_mut().insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    }
    if !response.headers().contains_key("x-frame-options") {
        response.headers_mut().insert("x-frame-options", HeaderValue::from_static("DENY"));
    }
    if !response.headers().contains_key("referrer-policy") {
        response.headers_mut().insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    }
    response
}

async fn file_transfer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    method: &Method,
    download: bool,
    path_name: &'static str,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, path_name) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let scope = query.get("scope").map(String::as_str).unwrap_or("home");
    let path = query.get("path").map(String::as_str).unwrap_or("");
    files::touch_metadata(&state.config, &user, scope, path);
    if user.guest {
        let (target, label) = match files::transfer_target(&state.config, &user, scope, path) {
            Ok(v) => v,
            Err(_) => return auth::v2_error("not-found", StatusCode::NOT_FOUND),
        };
        let root = match auth::scope_root(&state.config, &user, scope) {
            Ok(v) => v,
            Err(_) => return auth::v2_error("not-found", StatusCode::NOT_FOUND),
        };
        let path = match files::rel(&target, &root) {
            Ok(v) => v,
            Err(_) => return auth::v2_error("not-found", StatusCode::NOT_FOUND),
        };
        let namespace = crate::content_identity::namespace(&user.id, scope);
        let artifact = match crate::public_files::open_async(&state.config, &namespace, &path).await {
            Ok(v) => v,
            Err(response) => return response,
        };
        let mime = files::mime_for(&label);
        let mut response = crate::public_files::serve(artifact, &label, &headers, method, Some(&mime)).await;
        if download {
            response = attachment(response, &label)
        }
        response.headers_mut().insert("vary", HeaderValue::from_static("Cookie, Authorization"));
        return response;
    }

    let offload = std::env::var("NAS_HTTP_OFFLOAD_FILES")
        .ok()
        .is_some_and(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"));
    // accel_response refuses targets the front end cannot read. Falling through to
    // application streaming keeps the response correct instead of surfacing the
    // front end's 403 or a misleading 404.
    if offload && !crate::http_file::needs_application_response(&headers, method) {
        if let Ok(mut response) = files::accel_response(&state.config, &user, scope, path, download) {
            response.headers_mut().insert("vary", HeaderValue::from_static("Cookie, Authorization"));
            return response;
        }
        if files::transfer_target(&state.config, &user, scope, path).is_err() {
            return auth::v2_error("not-found", StatusCode::NOT_FOUND);
        }
    }
    let direct = std::env::var("NAS_DIRECT_DOWNLOAD")
        .ok()
        .is_some_and(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"));
    if direct {
        return match files::transfer_target(&state.config, &user, scope, path) {
            Ok((target, label)) => {
                let mime = files::mime_for(&label);
                let mut response = private_file(&target, &label, &headers, method, Some(&mime)).await;
                if download {
                    response = attachment(response, &label)
                }
                response.headers_mut().insert("vary", HeaderValue::from_static("Cookie, Authorization"));
                response
            }
            Err(_) => auth::v2_error("not-found", StatusCode::NOT_FOUND),
        };
    }
    // Offload is decided once above. Without an nginx front end an
    // X-Accel-Redirect reaches the client as an empty 200 body.
    match files::transfer_target(&state.config, &user, scope, path) {
        Ok((target, label)) => {
            let mime = files::mime_for(&label);
            let mut response = private_file(&target, &label, &headers, method, Some(&mime)).await;
            if download {
                response = attachment(response, &label)
            }
            response.headers_mut().insert("vary", HeaderValue::from_static("Cookie, Authorization"));
            response
        }
        Err(_) => auth::v2_error("not-found", StatusCode::NOT_FOUND),
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DownloadTicketClaims {
    v: u8,
    owner: String,
    epoch: i64,
    scope: String,
    path: String,
    name: String,
    digest: String,
    size: u64,
    exp: i64,
}

fn invalid_download_ticket() -> Response {
    auth::v2_error("download-ticket-invalid", StatusCode::NOT_FOUND)
}

async fn download_ticket_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/files/download-ticket") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let Some(obj) = body.as_object() else {
        return auth::v2_error("invalid-download-ticket-dto", StatusCode::BAD_REQUEST);
    };
    if obj.len() != 3
        || body.get("v").and_then(Value::as_i64) != Some(1)
        || body.get("scope").and_then(Value::as_str).is_none()
        || body.get("path").and_then(Value::as_str).is_none()
    {
        return auth::v2_error("invalid-download-ticket-dto", StatusCode::BAD_REQUEST);
    }
    let scope = body.get("scope").and_then(Value::as_str).unwrap_or("home");
    let path = body.get("path").and_then(Value::as_str).unwrap_or("");
    let (target, name) = match files::transfer_target(&state.config, &user, scope, path) {
        Ok(v) => v,
        Err(_) => return auth::v2_error("not-found", StatusCode::NOT_FOUND),
    };
    let root = match auth::scope_root(&state.config, &user, scope) {
        Ok(v) => v,
        Err(_) => return auth::v2_error("not-found", StatusCode::NOT_FOUND),
    };
    let path = match files::rel(&target, &root) {
        Ok(v) => v,
        Err(_) => return auth::v2_error("not-found", StatusCode::NOT_FOUND),
    };
    let namespace = crate::content_identity::namespace(&user.id, scope);
    let artifact = match crate::public_files::open_async(&state.config, &namespace, &path).await {
        Ok(v) => v,
        Err(response) => return response,
    };
    let exp = auth::now() + 120;
    let claims = DownloadTicketClaims {
        v: 2,
        owner: user.id,
        epoch: user.session_epoch,
        scope: scope.into(),
        path,
        name,
        digest: artifact.digest,
        size: artifact.size,
        exp,
    };
    let encoded = match serde_json::to_vec(&claims) {
        Ok(value) => URL_SAFE_NO_PAD.encode(value),
        Err(_) => return auth::v2_error("operation-failed", StatusCode::INTERNAL_SERVER_ERROR),
    };
    let mut signed = b"shnas/download-ticket/v2\0".to_vec();
    signed.extend_from_slice(encoded.as_bytes());
    let signature = URL_SAFE_NO_PAD.encode(security::hmac_sha256(state.config.secret.as_ref().as_slice(), &signed));
    auth::v2_ok(json!({"v":1,"url":format!("/d/d2.{encoded}.{signature}"),"expires":exp}))
}

async fn download_ticket_get(
    State(state): State<AppState>,
    AxumPath(token): AxumPath<String>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    if token.starts_with("a1.") {
        return crate::archive_jobs::download(&state.config, &token, &headers, &method).await;
    }
    if token.len() > 8192 {
        return invalid_download_ticket();
    }
    let parts = token.split('.').collect::<Vec<_>>();
    if parts.len() != 3 || parts[0] != "d2" {
        return invalid_download_ticket();
    }
    let mut signed = b"shnas/download-ticket/v2\0".to_vec();
    signed.extend_from_slice(parts[1].as_bytes());
    let expected = URL_SAFE_NO_PAD.encode(security::hmac_sha256(state.config.secret.as_ref().as_slice(), &signed));
    if !bool::from(expected.as_bytes().ct_eq(parts[2].as_bytes())) {
        return invalid_download_ticket();
    }
    let decoded = match URL_SAFE_NO_PAD.decode(parts[1]) {
        Ok(value) => value,
        Err(_) => return invalid_download_ticket(),
    };
    let claims = match serde_json::from_slice::<DownloadTicketClaims>(&decoded) {
        Ok(value) => value,
        Err(_) => return invalid_download_ticket(),
    };
    let now = auth::now();
    if claims.v != 2 || claims.exp <= now || claims.exp > now + 180 || claims.path.is_empty() || claims.name.is_empty()
    {
        return invalid_download_ticket();
    }
    let user = match crate::public_files::principal(&state.config, &claims.owner, Some(claims.epoch)) {
        Ok(v) => v,
        Err(_) => return invalid_download_ticket(),
    };
    let (_, label) = match files::transfer_target(&state.config, &user, &claims.scope, &claims.path) {
        Ok(v) => v,
        Err(_) => return invalid_download_ticket(),
    };
    if label != claims.name {
        return invalid_download_ticket();
    }
    let namespace = crate::content_identity::namespace(&user.id, &claims.scope);
    let artifact = match crate::public_files::open_async(&state.config, &namespace, &claims.path).await {
        Ok(v) => v,
        Err(response) => return response,
    };
    if artifact.size != claims.size || artifact.digest != claims.digest {
        return invalid_download_ticket();
    }
    let mime = files::mime_for(&claims.name);
    attachment(crate::public_files::serve(artifact, &claims.name, &headers, &method, Some(&mime)).await, &claims.name)
}

async fn download(
    state: State<AppState>,
    headers: HeaderMap,
    query: Query<HashMap<String, String>>,
    method: Method,
) -> Response {
    file_transfer(state, headers, query, &method, true, "/api/v2/files/download").await
}
async fn preview(
    state: State<AppState>,
    headers: HeaderMap,
    query: Query<HashMap<String, String>>,
    method: Method,
) -> Response {
    file_transfer(state, headers, query, &method, false, "/api/v2/files/preview").await
}

async fn storage(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/storage") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let scope = query.get("scope").cloned().unwrap_or_else(|| "home".into());
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || files::storage_summary(&config, &user, &scope)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(_)) | Err(_) => auth::v2_error("forbidden", StatusCode::FORBIDDEN),
    }
}

async fn info(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let _user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/info") {
        Ok(value) => value,
        Err(response) => return response,
    };
    auth::v2_ok(
        json!({"version":env!("CARGO_PKG_VERSION"),"release":env!("CARGO_PKG_VERSION"),"scope":query.get("scope").map(String::as_str).unwrap_or("home"),"upload_transport":{"protocol":1,"resumable":{"part_min":4*1024*1024u64,"part_max":32*1024*1024u64},"vault":{"protocol":vault::VAULT_UPLOAD_PROTOCOL,"chunk_min":vault::VAULT_CHUNK_MIN,"chunk_max":vault::VAULT_CHUNK_MAX,"part_overhead":vault::VAULT_PART_OVERHEAD,"part_hash":"sha256","cipher":"AES-256-GCM","session_ttl":vault::UPLOAD_TTL_SECONDS},"direct":{"enabled":!state.config.upload_public_base.is_empty(),"base":state.config.upload_public_base.as_str()}}}),
    )
}

async fn upload_token(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/upload-token") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let ttl = body.get("ttl").and_then(Value::as_i64).unwrap_or(3600);
    match auth::issue_upload_token(&state.config, &user, ttl) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => {
            let code = error.to_string();
            let status = if code == "forbidden" {
                StatusCode::FORBIDDEN
            } else if code == "authentication-required" {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            auth::v2_error(&code, status)
        }
    }
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, false, "/api/v2/logout") {
        Ok(value) => value,
        Err(response) => return response,
    };
    if let Ok(conn) = db::open(&state.config.db) {
        let _ = conn
            .execute("UPDATE sessions SET revoked=1 WHERE id=? AND user_id=?", rusqlite::params![user.sid, user.id]);
    }
    let mut response = auth::v2_ok(json!({"logged_out":true}));
    response.headers_mut().append(
        "set-cookie",
        HeaderValue::from_static("__Host-nas_session=; Max-Age=0; HttpOnly; SameSite=Strict; Path=/; Secure"),
    );
    response
        .headers_mut()
        .append("set-cookie", HeaderValue::from_static("nas_session=; Max-Age=0; HttpOnly; SameSite=Strict; Path=/"));
    response
        .headers_mut()
        .append("set-cookie", HeaderValue::from_static("nas_csrf=; Max-Age=0; SameSite=Strict; Path=/"));
    response
}

async fn file_mutation(
    State(state): State<AppState>,
    AxumPath(action): AxumPath<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let route = format!("/api/v2/files/{action}");
    let user = match auth::authenticate(&state.config, &headers, true, true, &route) {
        Ok(value) => value,
        Err(response) => return response,
    };
    if !matches!(action.as_str(), "mkdir" | "rename" | "move" | "copy" | "delete") {
        return auth::v2_error("not-found", StatusCode::NOT_FOUND);
    }
    let scope = field_str(&body, "scope", "home");
    let raw_path = field_str(&body, "path", "");
    let (root, src, owner) =
        match mutations::mutation_boundary(&state.config, &user, scope, raw_path, action == "mkdir") {
            Ok(value) => value,
            Err(error) => return api_error(error),
        };
    let src_meta = fs::symlink_metadata(&src).ok();
    if user.guest {
        let is_dir = src_meta.as_ref().is_some_and(|meta| meta.is_dir());
        if action == "mkdir" || action == "copy" || ((action == "rename" || action == "move") && is_dir) {
            return auth::v2_error("guest-folder-forbidden", StatusCode::FORBIDDEN);
        }
        if matches!(action.as_str(), "rename" | "move" | "delete") {
            let password = match guest_file_password_header(&headers) {
                Ok(value) => value,
                Err(error) => return api_error(error),
            }
            .or_else(|| body.get("guest_file_password").and_then(Value::as_str));
            if let Err(error) = editors::require_guest_file_password(
                &state.config,
                &user,
                scope,
                &root,
                &src,
                password,
                action == "delete" && is_dir,
            ) {
                return api_error(error);
            }
        }
    } else if action != "mkdir" {
        let recursive = src_meta.as_ref().is_some_and(|meta| meta.is_dir());
        let relative = match files::rel(&src, &root) {
            Ok(value) => value,
            Err(error) => return api_error(error),
        };
        if let Err(error) = mutations::require_shared_owner(&state.config, &user, scope, &relative, recursive) {
            return api_error(error);
        }
    }
    let result = (|| -> Result<Response> {
        match action.as_str() {
            "mkdir" => {
                let name = names::settled(&src, paths::valid_name(field_str(&body, "name", ""))?);
                let dst = src.join(name);
                paths::user_path(&root, &files::rel(&dst, &root)?)?;
                if dst == root {
                    anyhow::bail!("scope-root-mutation-forbidden")
                }
                let mut builder = fs::DirBuilder::new();
                builder.mode(0o770);
                builder.create(&dst)?;
                let relative = files::rel(&dst, &root)?;
                if scope == "shared" {
                    mutations::register_shared_owner(&state.config, &user.id, &relative)?;
                }
                mutations::audit_event(&state.config, &user.id, "file.mkdir", &relative, json!({}))?;
                Ok(auth::v2_json(StatusCode::CREATED, json!({})))
            }
            "rename" => {
                let name = names::composed(paths::valid_name(field_str(&body, "name", ""))?);
                let dst = src.with_file_name(&*name);
                let old_path = files::rel(&src, &root)?;
                let new_path = files::rel(&dst, &root)?;
                let journal =
                    mutations::prepare_mutation(&state.config, &user, scope, "rename", &old_path, &new_path, &root)?;
                if let Err(error) = mutations::rename_noreplace(&src, &dst) {
                    mutations::discard_mutation(&state.config, &journal);
                    return Err(error);
                }
                mutations::finalize_mutation(&state.config, &journal)?;
                Ok(auth::v2_ok(json!({})))
            }
            "move" => {
                let (_, dst_parent, _) = mutations::mutation_boundary(
                    &state.config,
                    &user,
                    scope,
                    field_str(&body, "destination", ""),
                    true,
                )?;
                if src.is_dir() && (dst_parent == src || dst_parent.starts_with(&src)) {
                    anyhow::bail!("invalid-destination")
                }
                let dst = dst_parent.join(src.file_name().context("invalid-destination")?);
                let old_path = files::rel(&src, &root)?;
                let new_path = files::rel(&dst, &root)?;
                let journal =
                    mutations::prepare_mutation(&state.config, &user, scope, "move", &old_path, &new_path, &root)?;
                if let Err(error) = mutations::rename_noreplace(&src, &dst) {
                    mutations::discard_mutation(&state.config, &journal);
                    return Err(error);
                }
                mutations::finalize_mutation(&state.config, &journal)?;
                Ok(auth::v2_ok(json!({})))
            }
            "copy" => {
                let (_, dst_parent, _) = mutations::mutation_boundary(
                    &state.config,
                    &user,
                    scope,
                    field_str(&body, "destination", ""),
                    true,
                )?;
                if src.is_dir() && (dst_parent == src || dst_parent.starts_with(&src)) {
                    anyhow::bail!("invalid-destination")
                }
                let dst = dst_parent.join(src.file_name().context("invalid-destination")?);
                paths::user_path(&root, &files::rel(&dst, &root)?)?;
                let reservation = mutations::check_quota(
                    &state.config,
                    owner.as_deref(),
                    &root,
                    scope,
                    mutations::growth_size(&src),
                )?;
                let copied = mutations::copy_noreplace(&src, &dst);
                mutations::release_quota(&state.config, reservation.as_deref());
                copied?;
                if scope == "shared" {
                    if let Err(error) = mutations::register_shared_copy_owners(
                        &state.config,
                        &user,
                        &files::rel(&src, &root)?,
                        &files::rel(&dst, &root)?,
                    ) {
                        if dst.is_dir() {
                            let _ = fs::remove_dir_all(&dst);
                        } else {
                            let _ = fs::remove_file(&dst);
                        }
                        return Err(error);
                    }
                }
                Ok(auth::v2_json(StatusCode::CREATED, json!({})))
            }
            "delete" => Ok(auth::v2_ok(mutations::delete(&state.config, &user, scope, &root, &src)?)),
            // Keep this defensive branch even though the allow-list above
            // currently makes it unreachable.  A future action added to the
            // route must become a normal API error instead of taking down the
            // request task through a panic.
            _ => Err(anyhow::anyhow!("unsupported-file-mutation")),
        }
    })();
    match result {
        Ok(response) => response,
        Err(error) => api_error(error),
    }
}

async fn delete_file(
    AxumPath(action): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if action != "delete" {
        return auth::v2_error("not-found", StatusCode::NOT_FOUND);
    }
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/files/delete") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let scope = query.get("scope").map(String::as_str).unwrap_or("home");
    let raw = query.get("path").map(String::as_str).unwrap_or("");
    let result = (|| -> Result<Value> {
        let (root, path, _) = mutations::mutation_boundary(&state.config, &user, scope, raw, false)?;
        if user.guest {
            editors::require_guest_file_password(
                &state.config,
                &user,
                scope,
                &root,
                &path,
                guest_file_password_header(&headers)?,
                path.is_dir(),
            )?
        } else {
            mutations::require_shared_owner(&state.config, &user, scope, &files::rel(&path, &root)?, path.is_dir())?
        };
        mutations::delete(&state.config, &user, scope, &root, &path)
    })();
    match result {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}

async fn trash_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/trash") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let scope = query.get("scope").cloned().unwrap_or_else(|| "home".into());
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || mutations::list_trash(&config, &user, &scope)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn versions_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/versions") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let scope = query.get("scope").cloned().unwrap_or_else(|| "home".into());
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || mutations::list_versions(&config, &user, &scope)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn version_capture(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/versions/capture") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let scope = field_str(&body, "scope", "home");
    let result = (|| -> Result<String> {
        let root = auth::scope_write_root(&state.config, &user, scope)?;
        let source = paths::user_path(&root, field_str(&body, "path", ""))?;
        mutations::capture_version(&state.config, &user, scope, &root, &source)
    })();
    match result {
        Ok(id) => auth::v2_json(StatusCode::CREATED, json!({"id":id})),
        Err(error) => api_error(error),
    }
}
async fn version_restore(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/versions/restore") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let scope = field_str(&body, "scope", "home");
    match mutations::restore_version(&state.config, &user, scope, field_str(&body, "id", "")) {
        Ok(()) => auth::v2_ok(json!({"restored":true})),
        Err(error) => api_error(error),
    }
}
async fn trash_restore(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/trash/restore") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let scope = field_str(&body, "scope", "home");
    let result = (|| -> Result<()> {
        let root = auth::scope_root(&state.config, &user, scope)?;
        let row = mutations::owned_trash(&state.config, &user, scope, field_str(&body, "id", ""))?;
        mutations::restore_from_trash(&state.config, &user, scope, &root, &row)
    })();
    match result {
        Ok(()) => auth::v2_ok(json!({"restored":true})),
        Err(error) => api_error(error),
    }
}
async fn trash_purge_one(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/trash/item") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let scope = query.get("scope").map(String::as_str).unwrap_or("home");
    let result = (|| -> Result<()> {
        let root = auth::scope_root(&state.config, &user, scope)?;
        let row = mutations::owned_trash(&state.config, &user, scope, &id)?;
        mutations::purge_from_trash(&state.config, &user, scope, &root, &row)
    })();
    match result {
        Ok(()) => auth::v2_ok(json!({"purged":true})),
        Err(error) => api_error(error),
    }
}
async fn trash_purge_all(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/trash") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let scope = query.get("scope").map(String::as_str).unwrap_or("home");
    let root = match auth::scope_root(&state.config, &user, scope) {
        Ok(value) => value,
        Err(error) => return api_error(error),
    };
    let conn = match db::open(&state.config.db) {
        Ok(value) => value,
        Err(_) => return auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    };
    let rows = {
        let mut stmt = match conn.prepare("SELECT * FROM trash WHERE owner_id=? AND scope=? ORDER BY created") {
            Ok(value) => value,
            Err(_) => return auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
        };
        match stmt.query_map(rusqlite::params![user.id, scope], |r| {
            Ok(mutations::TrashRow {
                id: r.get("id")?,
                owner_id: r.get("owner_id")?,
                scope: r.get("scope")?,
                path: r.get("path")?,
                storage: r.get("storage")?,
            })
        }) {
            Ok(iter) => iter.filter_map(Result::ok).collect::<Vec<_>>(),
            Err(_) => Vec::new(),
        }
    };
    drop(conn);
    let mut purged = 0;
    let mut failed = 0;
    for row in rows {
        match mutations::purge_from_trash(&state.config, &user, scope, &root, &row) {
            Ok(()) => purged += 1,
            Err(_) => failed += 1,
        }
    }
    auth::v2_ok(json!({"v":1,"purged":purged,"failed":failed}))
}

async fn shares_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/shares") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let scope = query.get("scope").cloned().unwrap_or_else(|| "home".into());
    let path = query.get("path").cloned().unwrap_or_default();
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || shares::list(&config, &user, &scope, &path)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn shares_create(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/shares") {
        Ok(value) => value,
        Err(response) => return response,
    };
    match shares::create(&state.config, &user, &body) {
        Ok(value) => auth::v2_json(StatusCode::CREATED, value),
        Err(error) => api_error(error),
    }
}
async fn share_revoke(State(state): State<AppState>, AxumPath(id): AxumPath<String>, headers: HeaderMap) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/shares/item") {
        Ok(value) => value,
        Err(response) => return response,
    };
    match shares::revoke(&state.config, &user, &id) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}
async fn public_share(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let remote = auth::remote_ip(peer, &headers, &state.config).to_string();
    shares::public_get(&state.config, &id, &remote, &headers, method == Method::HEAD).await
}
async fn public_share_unlock(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let remote = auth::remote_ip(peer, &headers, &state.config).to_string();
    shares::unlock(&state.config, &id, &remote, &headers, &body)
}
async fn public_request_page(State(state): State<AppState>, AxumPath(id): AxumPath<String>) -> Response {
    shares::request_page(&state.config, &id)
}
async fn public_request_upload(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Body,
) -> Response {
    let remote = auth::remote_ip(peer, &headers, &state.config).to_string();
    let name = query.get("name").map(String::as_str).unwrap_or("");
    shares::request_upload(&state.config, &id, &remote, &headers, name, body).await
}

async fn direct_upload_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Body,
) -> Response {
    let user = match auth::authenticate_upload(&state.config, &headers, true, "/api/v2/files/upload") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let scope = query.get("scope").map(String::as_str).unwrap_or("home");
    let path = query.get("path").map(String::as_str).unwrap_or("");
    let name = query.get("name").map(String::as_str).unwrap_or("");
    let key = query.get("idempotency_key").map(String::as_str).unwrap_or("");
    match uploads::direct_upload(&state.config, &user, &headers, scope, path, name, key, body).await {
        Ok(value) => auth::v2_json(StatusCode::CREATED, value),
        Err(error) => api_error(error),
    }
}

fn sync_api_user(
    config: &Config,
    headers: &HeaderMap,
    writable: bool,
    path: &str,
) -> Result<auth::SessionUser, Response> {
    if sync_tokens::has_sync_bearer(headers) {
        sync_tokens::authenticate(config, headers, writable, path)
    } else {
        auth::authenticate(config, headers, writable, true, path)
    }
}
fn sync_upload_user(
    config: &Config,
    headers: &HeaderMap,
    writable: bool,
    path: &str,
) -> Result<auth::SessionUser, Response> {
    if sync_tokens::has_sync_bearer(headers) {
        sync_tokens::authenticate(config, headers, writable, path)
    } else {
        auth::authenticate_upload(config, headers, writable, path)
    }
}
fn require_sync_token_home_upload(
    config: &Config,
    headers: &HeaderMap,
    user: &auth::SessionUser,
    id: &str,
) -> Result<(), Response> {
    if !sync_tokens::has_sync_bearer(headers) {
        return Ok(());
    }
    sync_tokens::require_home_upload(config, user, id).map_err(api_error)
}

async fn resumable_create(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let token_auth = sync_tokens::has_sync_bearer(&headers);
    let user = match sync_upload_user(&state.config, &headers, true, "/api/v2/uploads/resumable") {
        Ok(value) => value,
        Err(response) => return response,
    };
    if token_auth {
        let scope = body.get("scope").and_then(Value::as_str).unwrap_or("home");
        if let Err(error) = sync_tokens::require_scope(&state.config, &user, scope, true) {
            return api_error(error);
        }
    }
    match uploads::create(&state.config, &user, &body) {
        Ok(value) => auth::v2_json(StatusCode::CREATED, value),
        Err(error) => api_error(error),
    }
}
async fn resumable_lookup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate_upload(&state.config, &headers, false, "/api/v2/uploads/resumable/lookup") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let key = query.get("idempotency_key").map(String::as_str).unwrap_or("");
    match uploads::lookup(&state.config, &user, key) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}
async fn upload_conflicts(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate_upload(&state.config, &headers, true, "/api/v2/uploads/conflicts") {
        Ok(value) => value,
        Err(response) => return response,
    };
    match uploads::conflicts(&state.config, &user, &body) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}
async fn upload_conflicts_resolve(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match auth::authenticate_upload(&state.config, &headers, true, "/api/v2/uploads/conflicts/resolve") {
        Ok(value) => value,
        Err(response) => return response,
    };
    match uploads::resolve_conflicts(&state.config, &user, &body) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}
async fn resumable_status(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match sync_upload_user(&state.config, &headers, false, "/api/v2/uploads/resumable/item") {
        Ok(value) => value,
        Err(response) => return response,
    };
    if let Err(response) = require_sync_token_home_upload(&state.config, &headers, &user, &id) {
        return response;
    }
    let parts = query.get("parts").is_some_and(|v| v == "1");
    match uploads::status(&state.config, &user, &id, parts) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}
async fn resumable_put(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Body,
) -> Response {
    let user = match sync_upload_user(&state.config, &headers, true, "/api/v2/uploads/resumable/item") {
        Ok(value) => value,
        Err(response) => return response,
    };
    if let Err(response) = require_sync_token_home_upload(&state.config, &headers, &user, &id) {
        return response;
    }
    let part = match query.get("part") {
        Some(value) => match value.parse::<u64>() {
            Ok(v) => Some(v),
            Err(_) => return auth::v2_error("invalid-upload-part", StatusCode::BAD_REQUEST),
        },
        None => None,
    };
    match uploads::put_chunk(&state.config, &user, &headers, &id, part, body).await {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}
async fn resumable_complete(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate_upload(&state.config, &headers, true, "/api/v2/uploads/resumable/complete") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let object = match body.as_object() {
        Some(v) => v,
        None => return auth::v2_error("invalid-resumable-dto", StatusCode::BAD_REQUEST),
    };
    if object.len() != 2
        || object.get("v").and_then(Value::as_i64) != Some(1)
        || object.get("id").and_then(Value::as_str).is_none()
    {
        return auth::v2_error("invalid-resumable-dto", StatusCode::BAD_REQUEST);
    }
    let work = if user.guest {
        match scheduler::work(&state.config, "antivirus.scan", Duration::from_secs(2)).await {
            Ok(permit) => Some(permit),
            Err(_) => return crate::public_files::error_response(anyhow::anyhow!("antivirus-scan-unavailable")),
        }
    } else {
        None
    };
    let id = object["id"].as_str().unwrap().to_owned();
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || {
        let _work = work;
        uploads::complete(&config, &user, &id)
    })
    .await
    {
        Ok(Ok((value, created))) => auth::v2_json(if created { StatusCode::CREATED } else { StatusCode::OK }, value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn sync_resumable_complete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match sync_upload_user(&state.config, &headers, true, "/api/v2/sync/upload/complete") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let input = (|| -> Result<_> {
        let (version, scope) = sync_dto_scope(&body, 4)?;
        let expected = sync_revision(&body, version, 0)?;
        let id = body
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 128)
            .context("invalid-sync-request")?
            .to_owned();
        sync_tokens::require_scope(&state.config, &user, &scope, true)?;
        let file_id = match body.get("expected_file_id") {
            Some(Value::Null) if expected == 0 => None,
            Some(Value::String(id)) if expected > 0 => {
                Some(sync_catalog::decode_file_id(&state.config, &user, &scope, id, version, true)?)
            }
            _ => bail!("invalid-sync-request"),
        };
        Ok((version, scope, expected, id, file_id))
    })();
    let (version, scope, expected, id, file_id) = match input {
        Ok(value) => value,
        Err(error) => return api_error(error),
    };
    if let Err(response) = require_sync_token_home_upload(&state.config, &headers, &user, &id) {
        return response;
    }
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || -> Result<_> {
        let (mut value, created) =
            uploads::complete_sync_scoped(&config, &user, &id, &scope, file_id.as_deref(), expected)?;
        if version == 2 {
            value["v"] = json!(2);
            value["scope"] = json!(scope);
            let object = value.get_mut("object").context("sync-file-not-found")?.take();
            value["object"] = sync_catalog::response_object(&user, &scope, version, object);
        }
        Ok((value, created))
    })
    .await
    {
        Ok(Ok((value, created))) => auth::v2_json(if created { StatusCode::CREATED } else { StatusCode::OK }, value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn resumable_cancel(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    let user = match sync_upload_user(&state.config, &headers, true, "/api/v2/uploads/resumable/item") {
        Ok(value) => value,
        Err(response) => return response,
    };
    if let Err(response) = require_sync_token_home_upload(&state.config, &headers, &user, &id) {
        return response;
    }
    match uploads::cancel(&state.config, &user, &id) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}

/// Open once: response validators and bytes refer to the same regular file.
async fn private_file(
    path: &Path,
    label: &str,
    headers: &HeaderMap,
    method: &Method,
    content_type: Option<&str>,
) -> Response {
    private_file_with_etag(path, label, headers, method, content_type, None).await
}

async fn private_file_with_etag(
    path: &Path,
    label: &str,
    headers: &HeaderMap,
    method: &Method,
    content_type: Option<&str>,
    etag: Option<&str>,
) -> Response {
    let mut options = fs::OpenOptions::new();
    options.read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    let file = match options.open(path) {
        Ok(v) => v,
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };
    crate::http_file::serve_opened(file, label, headers, method, content_type, etag, None).await
}

async fn managed_private_file(
    config: &Config,
    path: &Path,
    label: &str,
    headers: &HeaderMap,
    method: &Method,
    content_type: Option<&str>,
    download: bool,
) -> Response {
    if crate::derivative_cache::contains(config, path) {
        let cfg = config.clone();
        let target = path.to_path_buf();
        let file = match tokio::task::spawn_blocking(move || crate::derivative_cache::open(&cfg, &target)).await {
            Ok(Ok(file)) => file,
            Ok(Err(error)) => return document_error(error),
            Err(_) => return auth::v2_error("preview-cache-unavailable", StatusCode::SERVICE_UNAVAILABLE),
        };
        let response = crate::http_file::serve_opened(file, label, headers, method, content_type, None, None).await;
        return if download { attachment(response, label) } else { response };
    }
    let offload = std::env::var("NAS_HTTP_OFFLOAD_ARTIFACTS")
        .ok()
        .is_some_and(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"));
    if offload && !crate::http_file::needs_application_response(headers, method) {
        if let Ok(mut response) = files::accel_resolved_response(config, path, label, download) {
            if let Ok(meta) = fs::symlink_metadata(path) {
                if meta.is_file() && !meta.file_type().is_symlink() {
                    response
                        .headers_mut()
                        .insert("content-length", HeaderValue::from_str(&meta.len().to_string()).unwrap());
                }
            }
            if let Some(content_type) = content_type {
                if let Ok(value) = HeaderValue::from_str(content_type) {
                    response.headers_mut().insert("content-type", value);
                }
            }
            response.headers_mut().insert("cache-control", HeaderValue::from_static("private, no-store"));
            return response;
        }
    }
    let mut response = private_file(path, label, headers, method, content_type).await;
    if download {
        response = attachment(response, label)
    }
    response
}

pub(crate) fn document_error(error: anyhow::Error) -> Response {
    if error.to_string().starts_with("antivirus-") || error.to_string().starts_with("public-upload-") {
        return crate::public_files::error_response(error);
    }
    if error.is::<std::io::Error>() {
        return api_error(error);
    }
    let code = error.to_string();
    let public = code.split(':').next().unwrap_or(&code);
    let status = match public {
        "not-found" | "archive-member-missing" => StatusCode::NOT_FOUND,
        "unsupported-media"
        | "media-unreadable"
        | "invalid-archive"
        | "archive-member-is-directory"
        | "archive-encrypted" => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "media-too-large" | "archive-member-too-large" | "archive-too-large" => StatusCode::PAYLOAD_TOO_LARGE,
        "preview-timeout" => StatusCode::GATEWAY_TIMEOUT,
        "preview-disabled"
        | "preview-unavailable"
        | "preview-cache-unavailable"
        | "preview-cache-busy"
        | "preview-cache-full"
        | "render-sandbox-unavailable"
        | "resource-budget-busy"
        | "scheduler-interactive-busy" => StatusCode::SERVICE_UNAVAILABLE,
        "destination-exists" => StatusCode::CONFLICT,
        "quota-exceeded"
        | "folder-quota-exceeded"
        | "group-quota-exceeded"
        | "shared-quota-exceeded"
        | "appliance-quota-exceeded" => StatusCode::INSUFFICIENT_STORAGE,
        "forbidden" => StatusCode::FORBIDDEN,
        _ => StatusCode::BAD_REQUEST,
    };
    auth::v2_error(public, status)
}
async fn cached_private_file(
    config: &Config,
    path: &Path,
    label: &str,
    etag: &str,
    content_type: &str,
    headers: &HeaderMap,
    method: &Method,
) -> Response {
    let mut response = if crate::derivative_cache::contains(config, path) {
        let cfg = config.clone();
        let target = path.to_path_buf();
        let file = match tokio::task::spawn_blocking(move || crate::derivative_cache::open(&cfg, &target)).await {
            Ok(Ok(file)) => file,
            Ok(Err(error)) => return document_error(error),
            Err(_) => return auth::v2_error("preview-cache-unavailable", StatusCode::SERVICE_UNAVAILABLE),
        };
        crate::http_file::serve_opened(file, label, headers, method, Some(content_type), Some(etag), None).await
    } else if crate::http_file::needs_application_response(headers, method) {
        private_file_with_etag(path, label, headers, method, Some(content_type), Some(etag)).await
    } else {
        managed_private_file(config, path, label, headers, method, Some(content_type), false).await
    };
    if let Ok(value) = HeaderValue::from_str(etag) {
        response.headers_mut().insert("etag", value);
    }
    response.headers_mut().insert("cache-control", HeaderValue::from_static("private, max-age=604800, immutable"));
    response
}

// The task owns admission until its conversion finishes. Dropping a request or
// a JoinHandle must not make capacity available while a blocking child still
// consumes it. All converter operations themselves have bounded deadlines.
async fn preview_task<T, F>(config: &Config, wait: Duration, work: F) -> Result<T>
where
    T: Send + 'static,
    F: std::future::Future<Output = Result<T>> + Send + 'static,
{
    let permit = scheduler::work(config, "interactive.preview", wait).await?;
    tokio::spawn(async move {
        let _permit = permit;
        work.await
    })
    .await
    .context("preview-unavailable")?
}
async fn preview_blocking<T, F>(config: &Config, wait: Duration, work: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    let permit = scheduler::work(config, "interactive.preview", wait).await?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .context("preview-unavailable")?
}

#[cfg(test)]
mod preview_admission_tests {
    use super::*;
    #[tokio::test]
    async fn cancelled_preview_requests_retain_the_shared_budget_until_the_worker_finishes() {
        for blocking in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let config = Config::test(directory.path());
            db::initialize(&config).unwrap();
            let worker_config = config.clone();
            let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
            let (continue_tx, continue_rx) = tokio::sync::oneshot::channel();
            let request = tokio::spawn(async move {
                if blocking {
                    preview_blocking(&worker_config, Duration::from_secs(1), move || {
                        let _ = entered_tx.send(());
                        continue_rx.blocking_recv().context("fixture-cancelled")?;
                        Ok(())
                    })
                    .await
                } else {
                    preview_task(&worker_config, Duration::from_secs(1), async move {
                        let _ = entered_tx.send(());
                        continue_rx.await.context("fixture-cancelled")?;
                        Ok(())
                    })
                    .await
                }
            });
            tokio::time::timeout(Duration::from_secs(3), entered_rx).await.unwrap().unwrap();
            request.abort();
            assert!(request.await.unwrap_err().is_cancelled());
            assert_eq!(scheduler::shared_snapshot(&config)["cpu_slots"]["active"], 1);
            continue_tx.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(3), async {
                while scheduler::shared_snapshot(&config)["cpu_slots"]["active"] != 0 {
                    tokio::time::sleep(Duration::from_millis(10)).await
                }
            })
            .await
            .unwrap();
            assert_eq!(scheduler::shared_snapshot(&config)["memory_reservations"]["active_bytes"], 0);
        }
    }
}

async fn file_thumbnail(
    State(state): State<AppState>,
    headers: HeaderMap,
    method: Method,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/files/thumbnail") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    let (scope, path) =
        (q.get("scope").cloned().unwrap_or_else(|| "home".to_owned()), q.get("path").cloned().unwrap_or_default());
    let result = match documents::ready_thumbnail(&config, &user, &scope, &path).await {
        Ok(Some(ready)) => Ok(ready),
        Ok(None) => {
            preview_task(&state.config, Duration::from_secs(1), async move {
                documents::thumbnail(&config, &user, &scope, &path).await
            })
            .await
        }
        Err(error) => Err(error),
    };
    match result {
        Ok((path, label, etag)) => {
            cached_private_file(&state.config, &path, &label, &etag, "image/jpeg", &headers, &method).await
        }
        Err(e) => document_error(e),
    }
}
async fn file_video_info(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/files/video-info") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    let result = preview_task(&state.config, Duration::from_secs(5), async move {
        documents::video_info(
            &config,
            &user,
            q.get("scope").map(String::as_str).unwrap_or("home"),
            q.get("path").map(String::as_str).unwrap_or(""),
        )
        .await
    })
    .await;
    match result {
        Ok(info) => auth::v2_ok(info),
        Err(e) => document_error(e),
    }
}
async fn file_subtitles(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/files/subtitles") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let asked = |name: &str| q.get(name).map(String::as_str);
    match documents::subtitles(&state.config, &user, asked("scope").unwrap_or("home"), asked("path").unwrap_or(""))
        .await
    {
        Ok(found) => auth::v2_ok(found),
        Err(e) => document_error(e),
    }
}
async fn file_document(
    State(state): State<AppState>,
    headers: HeaderMap,
    method: Method,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/files/document") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    let result = preview_task(&state.config, Duration::from_secs(1), async move {
        documents::document(
            &config,
            &user,
            q.get("scope").map(String::as_str).unwrap_or("home"),
            q.get("path").map(String::as_str).unwrap_or(""),
        )
        .await
    })
    .await;
    match result {
        Ok((path, label, etag, ct)) => {
            cached_private_file(&state.config, &path, &label, &etag, &ct, &headers, &method).await
        }
        Err(e) => document_error(e),
    }
}
async fn file_archive_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/files/archive-list") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    let result = preview_task(&state.config, Duration::from_secs(1), async move {
        documents::archive_list(
            &config,
            &user,
            q.get("scope").map(String::as_str).unwrap_or("home"),
            q.get("path").map(String::as_str).unwrap_or(""),
            q.get("inner").map(String::as_str).unwrap_or(""),
        )
        .await
    })
    .await;
    match result {
        Ok(v) => auth::v2_ok(v),
        Err(e) => document_error(e),
    }
}
async fn file_archive_member(
    State(state): State<AppState>,
    headers: HeaderMap,
    method: Method,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/files/archive-member") {
        Ok(v) => v,
        Err(r) => return r,
    };
    if q.get("member").is_none_or(String::is_empty) {
        return auth::v2_error("invalid-archive-member", StatusCode::BAD_REQUEST);
    }
    let download = q.get("download").is_some_and(|v| v == "1");
    let config = Arc::clone(&state.config);
    let result = preview_task(&state.config, Duration::from_secs(1), async move {
        documents::archive_member(
            &config,
            &user,
            q.get("scope").map(String::as_str).unwrap_or("home"),
            q.get("path").map(String::as_str).unwrap_or(""),
            q.get("member").map(String::as_str).unwrap_or(""),
        )
        .await
    })
    .await;
    match result {
        Ok((path, label)) => {
            let ct = mime_guess::from_path(&label).first_raw().unwrap_or("application/octet-stream");
            let mut response =
                managed_private_file(&state.config, &path, &label, &headers, &method, Some(ct), download).await;
            if !download {
                response.headers_mut().insert(
                    "content-disposition",
                    HeaderValue::from_str(&names::disposition("inline", &label)).unwrap(),
                );
            }
            response
        }
        Err(e) => document_error(e),
    }
}
async fn file_archive_create(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let _archive_permit = match crate::archive_jobs::try_build() {
        Ok(p) => p,
        Err(_) => return auth::v2_error("archive-capacity-exceeded", StatusCode::TOO_MANY_REQUESTS),
    };
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/files/archive") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let obj = match body.as_object() {
        Some(v) if v.len() == 3 && body.get("v").and_then(Value::as_i64) == Some(1) => v,
        _ => return auth::v2_error("invalid-archive-dto", StatusCode::BAD_REQUEST),
    };
    let scope = field_str(&body, "scope", "home").to_owned();
    let Some(paths) = obj
        .get("paths")
        .and_then(Value::as_array)
        .and_then(|a| a.iter().map(|v| v.as_str().map(ToOwned::to_owned)).collect::<Option<Vec<_>>>())
    else {
        return auth::v2_error("invalid-archive-dto", StatusCode::BAD_REQUEST);
    };
    let config = Arc::clone(&state.config);
    match preview_blocking(&state.config, Duration::from_secs(2), move || {
        documents::archive_bundle(&config, &user, &scope, &paths)
    })
    .await
    {
        Ok((file, size, name)) => {
            let f = tokio::fs::File::from_std(file);
            let mut response =
                Response::new(Body::from_stream(ReaderStream::with_capacity(f, files::STREAM_CHUNK_BYTES)));
            auth::apply_common_headers(response.headers_mut());
            response.headers_mut().insert("content-type", HeaderValue::from_static("application/zip"));
            response.headers_mut().insert("content-length", HeaderValue::from_str(&size.to_string()).unwrap());
            response.headers_mut().insert("cache-control", HeaderValue::from_static("private, no-store"));
            attachment(response, &name)
        }
        Err(e) => document_error(e),
    }
}
fn editor_error(error: anyhow::Error) -> Response {
    if mutations::is_exists_error(&error) {
        return auth::v2_error("destination-exists", StatusCode::CONFLICT);
    }
    if error.to_string().starts_with("antivirus-") || error.to_string().starts_with("public-upload-") {
        return crate::public_files::error_response(error);
    }
    let code = error.to_string();
    let public = code.split(':').next().unwrap_or(&code);
    let status = match public {
        "guest-file-throttled" => StatusCode::TOO_MANY_REQUESTS,
        "forbidden" | "shared-owner-required" | "guest-scope-forbidden" | "guest-file-password-invalid" => {
            StatusCode::FORBIDDEN
        }
        "not-found" | "office-source-expired" => StatusCode::NOT_FOUND,
        "unsupported-media" | "office-invalid-output-type" => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "editor-conflict" | "office-source-version-changed" => StatusCode::CONFLICT,
        "destination-exists" => StatusCode::CONFLICT,
        "editor-source-too-large" | "office-result-too-large" => StatusCode::PAYLOAD_TOO_LARGE,
        "quota-exceeded"
        | "appliance-quota-exceeded"
        | "folder-quota-exceeded"
        | "group-quota-exceeded"
        | "shared-quota-exceeded" => StatusCode::INSUFFICIENT_STORAGE,
        "office-disabled" => StatusCode::SERVICE_UNAVAILABLE,
        "office-unreachable"
        | "office-bad-result-url"
        | "office-convert-failed"
        | "office-convert-error"
        | "office-convert-invalid-result" => StatusCode::BAD_GATEWAY,
        "office-convert-timeout" => StatusCode::GATEWAY_TIMEOUT,
        _ => StatusCode::BAD_REQUEST,
    };
    auth::v2_error(public, status)
}
pub(crate) fn attachment(mut r: Response, label: &str) -> Response {
    r.headers_mut()
        .insert("content-disposition", HeaderValue::from_str(&names::disposition("attachment", label)).unwrap());
    r
}
async fn editor_session_handler(kind: &'static str, state: AppState, headers: HeaderMap, body: Value) -> Response {
    let path = format!("/api/v2/files/{kind}-session");
    let user = match auth::authenticate(&state.config, &headers, true, true, &path) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match editors::editor_session(&state.config, &user, kind, &body) {
        Ok(v) => auth::v2_ok(v),
        Err(e) => editor_error(e),
    }
}
async fn hwp_session(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    editor_session_handler("hwp", state, headers, body).await
}
async fn text_session(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    editor_session_handler("text", state, headers, body).await
}
async fn editor_content_handler(
    kind: &'static str,
    state: AppState,
    headers: HeaderMap,
    method: Method,
    q: HashMap<String, String>,
) -> Response {
    let path = format!("/api/v2/files/{kind}-content");
    let user = match auth::authenticate(&state.config, &headers, false, true, &path) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match editors::editor_content(&state.config, &user, kind, &q) {
        Ok((p, label)) => {
            if user.guest {
                let scope = q.get("scope").map(String::as_str).unwrap_or("home");
                let root = match auth::scope_root(&state.config, &user, scope) {
                    Ok(v) => v,
                    Err(e) => return editor_error(e),
                };
                let path = match files::rel(&p, &root) {
                    Ok(v) => v,
                    Err(e) => return editor_error(e),
                };
                let namespace = crate::content_identity::namespace(&user.id, scope);
                let artifact = match crate::public_files::open_async(&state.config, &namespace, &path).await {
                    Ok(v) => v,
                    Err(r) => return r,
                };
                crate::public_files::serve(artifact, &label, &headers, &method, None).await
            } else {
                managed_private_file(&state.config, &p, &label, &headers, &method, None, false).await
            }
        }
        Err(e) => editor_error(e),
    }
}
async fn hwp_content(
    State(state): State<AppState>,
    headers: HeaderMap,
    method: Method,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    editor_content_handler("hwp", state, headers, method, q).await
}
async fn text_content(
    State(state): State<AppState>,
    headers: HeaderMap,
    method: Method,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    editor_content_handler("text", state, headers, method, q).await
}
async fn stream_editor_body(path: &Path, body: Body, limit: u64) -> Result<u64> {
    let mut file = tokio_fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).await?;
    let mut stream = body.into_data_stream();
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        total = total.saturating_add(chunk.len() as u64);
        if total > limit {
            let _ = tokio_fs::remove_file(path).await;
            anyhow::bail!("invalid-editor-body")
        };
        file.write_all(&chunk).await?
    }
    file.flush().await?;
    file.sync_all().await?;
    Ok(total)
}
async fn editor_save_handler(
    kind: &'static str,
    state: AppState,
    headers: HeaderMap,
    q: HashMap<String, String>,
    body: Body,
) -> Response {
    let path = format!("/api/v2/files/{kind}-save");
    let user = match auth::authenticate(&state.config, &headers, true, true, &path) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if kind == "hwp" {
        let staging = match editors::editor_staging_path(&state.config, &user, kind, &q, false) {
            Ok(v) => v,
            Err(e) => return editor_error(e),
        };
        let size = match stream_editor_body(&staging, body, editors::editor_body_limit(kind) as u64).await {
            Ok(v) => v,
            Err(e) => {
                let _ = tokio_fs::remove_file(&staging).await;
                return editor_error(e);
            }
        };
        let config = Arc::clone(&state.config);
        return match tokio::task::spawn_blocking(move || {
            let result = editors::editor_save_staged(&config, &user, kind, &q, &staging, size);
            let _ = fs::remove_file(&staging);
            result
        })
        .await
        {
            Ok(Ok(v)) => auth::v2_ok(v),
            Ok(Err(e)) => editor_error(e),
            Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
        };
    }
    let limit =
        std::env::var("NAS_TEXT_EDIT_MAX").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(4 * 1024 * 1024);
    let bytes = match axum::body::to_bytes(body, limit).await {
        Ok(v) => v,
        Err(_) => return auth::v2_error("invalid-editor-body", StatusCode::BAD_REQUEST),
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || editors::editor_save(&config, &user, kind, &q, &bytes)).await {
        Ok(Ok(v)) => auth::v2_ok(v),
        Ok(Err(e)) => editor_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn hwp_save(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Body,
) -> Response {
    editor_save_handler("hwp", state, headers, q, body).await
}
async fn text_save(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Body,
) -> Response {
    editor_save_handler("text", state, headers, q, body).await
}
async fn editor_save_as_handler(
    kind: &'static str,
    state: AppState,
    headers: HeaderMap,
    q: HashMap<String, String>,
    body: Body,
) -> Response {
    let path = format!("/api/v2/files/{kind}-save-as");
    let user = match auth::authenticate(&state.config, &headers, true, true, &path) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if kind == "hwp" {
        let staging = match editors::editor_staging_path(&state.config, &user, kind, &q, true) {
            Ok(v) => v,
            Err(e) => return editor_error(e),
        };
        let size = match stream_editor_body(&staging, body, editors::editor_body_limit(kind) as u64).await {
            Ok(v) => v,
            Err(e) => {
                let _ = tokio_fs::remove_file(&staging).await;
                return editor_error(e);
            }
        };
        let result = editors::editor_save_as_staged(&state.config, &user, kind, &q, staging.clone(), size).await;
        let _ = tokio_fs::remove_file(&staging).await;
        return match result {
            Ok(v) => auth::v2_ok(v),
            Err(e) => editor_error(e),
        };
    }
    let limit =
        std::env::var("NAS_TEXT_EDIT_MAX").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(4 * 1024 * 1024);
    let bytes = match axum::body::to_bytes(body, limit).await {
        Ok(v) => v.to_vec(),
        Err(_) => return auth::v2_error("invalid-editor-body", StatusCode::BAD_REQUEST),
    };
    match editors::editor_save_as(&state.config, &user, kind, &q, bytes).await {
        Ok(v) => auth::v2_ok(v),
        Err(e) => editor_error(e),
    }
}
async fn hwp_save_as(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Body,
) -> Response {
    editor_save_as_handler("hwp", state, headers, q, body).await
}
async fn text_save_as(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Body,
) -> Response {
    editor_save_as_handler("text", state, headers, q, body).await
}
async fn guest_edit(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/files/guest-edit") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let password = headers.get("x-shnas-guest-file-password").and_then(|v| v.to_str().ok()).unwrap_or("");
    match editors::guest_edit(&state.config, &user, &body, password) {
        Ok(v) => auth::v2_ok(v),
        Err(e) => editor_error(e),
    }
}
async fn office_session(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/files/office-session") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match editors::office_session(&state.config, &user, &body) {
        Ok(v) => auth::v2_ok(v),
        Err(e) => editor_error(e),
    }
}
async fn office_content(
    State(state): State<AppState>,
    headers: HeaderMap,
    method: Method,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    match editors::office_content(&state.config, &q) {
        Ok((artifact, label)) => {
            attachment(crate::public_files::serve(artifact, &label, &headers, &method, None).await, &label)
        }
        Err(e) => editor_error(e),
    }
}
async fn office_source(
    State(state): State<AppState>,
    headers: HeaderMap,
    method: Method,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    match editors::office_source(&state.config, q.get("token").map(String::as_str).unwrap_or("")) {
        Ok((artifact, label)) => {
            attachment(crate::public_files::serve(artifact, &label, &headers, &method, None).await, &label)
        }
        Err(e) => editor_error(e),
    }
}
async fn office_callback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Body,
) -> Response {
    let raw = match axum::body::to_bytes(body, 1024 * 1024).await {
        Ok(v) => v,
        Err(_) => return auth::v2_error("invalid-office-callback", StatusCode::BAD_REQUEST),
    };
    let value: Value = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(_) => return auth::v2_error("invalid-office-callback", StatusCode::BAD_REQUEST),
    };
    match editors::office_callback(&state.config, &q, &headers, &value).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => editor_error(e),
    }
}
async fn office_place(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/files/office-place") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match editors::office_place(&state.config, &user, &q) {
        Ok(v) => auth::v2_ok(v),
        Err(e) => editor_error(e),
    }
}
async fn office_save_as(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    Json(body): Json<Value>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/files/office-save-as") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match editors::office_save_as(&state.config, &user, &q, &body).await {
        Ok(v) => auth::v2_ok(v),
        Err(e) => editor_error(e),
    }
}
async fn office_convert_save(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    Json(body): Json<Value>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/files/office-convert-save") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match editors::office_convert_save(&state.config, &user, &q, &body).await {
        Ok(v) => auth::v2_ok(v),
        Err(e) => editor_error(e),
    }
}

async fn file_pdf_tool(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/files/pdf-tool") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = state.config.clone();
    match preview_task(
        &state.config,
        Duration::from_secs(1),
        async move { pdf_tools::execute(&config, &user, &body).await },
    )
    .await
    {
        Ok(v) => auth::v2_json(StatusCode::CREATED, v),
        Err(e) => {
            let code = e.to_string();
            let public = code.split(':').next().unwrap_or(&code);
            let status = match public {
                "not-found" | "destination-not-found" => StatusCode::NOT_FOUND,
                "destination-exists" => StatusCode::CONFLICT,
                "forbidden" => StatusCode::FORBIDDEN,
                "pdf-tool-source-too-large" | "pdf-tool-result-too-large" => StatusCode::PAYLOAD_TOO_LARGE,
                "quota-exceeded"
                | "appliance-quota-exceeded"
                | "folder-quota-exceeded"
                | "group-quota-exceeded"
                | "shared-quota-exceeded" => StatusCode::INSUFFICIENT_STORAGE,
                "pdf-tool-timeout" => StatusCode::GATEWAY_TIMEOUT,
                "pdf-tool-unavailable" | "pdf-tool-busy" | "resource-budget-busy" | "scheduler-interactive-busy" => {
                    StatusCode::SERVICE_UNAVAILABLE
                }
                "pdf-tool-input-unsupported"
                | "pdf-tool-processing-failed"
                | "pdf-tool-invalid-option"
                | "pdf-tool-invalid-pages"
                | "pdf-tool-invalid-password"
                | "pdf-tool-unsupported" => StatusCode::UNPROCESSABLE_ENTITY,
                _ => StatusCode::BAD_REQUEST,
            };
            auth::v2_error(public, status)
        }
    }
}
fn media_error(error: anyhow::Error) -> Response {
    let code = error.to_string();
    let status = match code.as_str() {
        "feature-disabled" | "forbidden" => StatusCode::FORBIDDEN,
        "not-found" => StatusCode::NOT_FOUND,
        "media-not-ready" => StatusCode::CONFLICT,
        "media-result-unavailable" => StatusCode::CONFLICT,
        "unsupported-media" => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        _ => StatusCode::BAD_REQUEST,
    };
    auth::v2_error(&code, status)
}
async fn media_gallery(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/media/gallery") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let scope = query.get("scope").cloned().unwrap_or_else(|| "home".into());
    let limit = query.get("limit").and_then(|v| v.parse::<i64>().ok()).unwrap_or(100).clamp(1, 200);
    let cursor = query.get("cursor").cloned().unwrap_or_default();
    let path = query.get("path").cloned().unwrap_or_default();
    let album = query.get("album").cloned().unwrap_or_default();
    let place = query.get("place").and_then(|v| v.parse().ok()).unwrap_or(0);
    let before = query.get("before").and_then(|v| v.parse::<i64>().ok());
    let Ok(area) = asked_area(&query) else {
        return auth::v2_error("invalid-area", StatusCode::BAD_REQUEST);
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || {
        let only = photo_library::Only { album: &album, place, area };
        media::gallery(&config, &user, &scope, &path, limit, &cursor, before, only)
    })
    .await
    {
        Ok(Ok((items, next))) => auth::v2_ok(json!({"v":1,"items":items,"next_cursor":next})),
        Ok(Err(e)) => media_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
/// Albums: `GET` lists those of a space, the others change one.
async fn albums(
    State(state): State<AppState>,
    method: Method,
    id: Option<AxumPath<String>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, method != Method::GET, true, "/api/v2/albums") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    let work = move || -> Result<Value> {
        if method == Method::GET {
            let scope = query.get("scope").map_or("home", String::as_str);
            return Ok(json!({"v":1,"albums":albums::list(&config, &user, scope)?}));
        }
        let id = id.map(|AxumPath(id)| id).unwrap_or_default();
        if method == Method::DELETE {
            return Ok(json!({"v":1,"id":albums::change(&config, &user, albums::Change::Delete { id: &id })?}));
        }
        let body: Value = serde_json::from_slice(&body).map_err(|_| anyhow::anyhow!("invalid-album-dto"))?;
        let known = ["v", "scope", "name", "add", "remove"];
        if body["v"].as_i64() != Some(1)
            || !body.as_object().is_some_and(|o| o.keys().all(|k| known.contains(&k.as_str())))
        {
            bail!("invalid-album-dto")
        }
        let paths = |key: &str| match &body[key] {
            Value::Null => Ok(Vec::new()),
            Value::Array(all) => all.iter().map(|v| v.as_str().context("invalid-album-dto")).collect(),
            _ => bail!("invalid-album-dto"),
        };
        let change = if method == Method::POST {
            albums::Change::Create { scope: field_str(&body, "scope", "home"), name: field_str(&body, "name", "") }
        } else {
            albums::Change::Edit { id: &id, name: body["name"].as_str(), add: paths("add")?, remove: paths("remove")? }
        };
        Ok(json!({"v":1,"id":albums::change(&config, &user, change)?}))
    };
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(e)) => media_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn media_months(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/media/months") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let scope = query.get("scope").cloned().unwrap_or_else(|| "home".into());
    let album = query.get("album").cloned().unwrap_or_default();
    let place = query.get("place").and_then(|v| v.parse().ok()).unwrap_or(0);
    let offset = query.get("offset").and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let Ok(area) = asked_area(&query) else {
        return auth::v2_error("invalid-area", StatusCode::BAD_REQUEST);
    };
    let config = Arc::clone(&state.config);
    let only = move || {
        photo_library::months(&config, &user, &scope, offset, photo_library::Only { album: &album, place, area })
    };
    match tokio::task::spawn_blocking(only).await {
        Ok(Ok(months)) => auth::v2_ok(json!({"v":1,"months":months})),
        Ok(Err(e)) => media_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn media_places(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/media/places") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let scope = query.get("scope").cloned().unwrap_or_else(|| "home".into());
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || crate::places::list(&config, &user, &scope)).await {
        Ok(Ok(places)) => auth::v2_ok(json!({"v":1,"places":places})),
        Ok(Err(e)) => media_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn media_map(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/media/map") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Ok(area) = asked_area(&query) else {
        return auth::v2_error("invalid-area", StatusCode::BAD_REQUEST);
    };
    let zoom = query.get("zoom").and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let scope = query.get("scope").cloned().unwrap_or_else(|| "home".into());
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || crate::photo_map::map(&config, &user, &scope, area, zoom)).await {
        Ok(Ok(map)) => auth::v2_ok(map),
        Ok(Err(e)) => media_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
/// A part of the map: `area=west,south,east,north`. Something else in it is an error, not everything.
fn asked_area(query: &HashMap<String, String>) -> std::result::Result<Option<crate::places::Area>, ()> {
    query.get("area").map(|text| crate::places::area(text).ok_or(())).transpose()
}
async fn media_asset(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/media/assets") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match media::asset(&state.config, &user, &id) {
        Ok((p, label)) => managed_private_file(&state.config, &p, &label, &headers, &method, None, false).await,
        Err(e) => media_error(e),
    }
}
async fn media_derivative_status(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/media/derivatives") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || media::derivative(&config, &user, &id)).await {
        Ok(Ok(v)) => auth::v2_ok(v),
        Ok(Err(e)) => media_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn media_derivative_artifact(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/media/derivatives/artifact") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match media::derivative_artifact(&state.config, &user, &id) {
        Ok(p) => {
            managed_private_file(&state.config, &p, "derivative.jpg", &headers, &method, Some("image/jpeg"), false)
                .await
        }
        Err(e) => media_error(e),
    }
}
async fn media_index(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/media/index") {
        Ok(v) => v,
        Err(r) => return r,
    };
    if body.as_object().is_none_or(|o| o.len() != 3)
        || body.get("v").and_then(Value::as_i64) != Some(1)
        || body.get("scope").and_then(Value::as_str).is_none()
        || body.get("path").and_then(Value::as_str).is_none()
    {
        return auth::v2_error("invalid-media-dto", StatusCode::BAD_REQUEST);
    };
    let scope = body["scope"].as_str().unwrap();
    let root = match auth::scope_root(&state.config, &user, scope) {
        Ok(v) => v,
        Err(_) => return auth::v2_error("forbidden", StatusCode::FORBIDDEN),
    };
    let source = match paths::safe_path(&root, body["path"].as_str().unwrap()) {
        Ok(v) => v,
        Err(e) => return media_error(e),
    };
    match media::index(&state.config, &user, scope, &root, &source) {
        Ok((id, kind)) => auth::v2_json(StatusCode::CREATED, json!({"v":1,"id":id,"kind":kind,"indexed":true})),
        Err(e) => media_error(e),
    }
}
async fn media_derivative_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/media/derivatives") {
        Ok(v) => v,
        Err(r) => return r,
    };
    if body.as_object().is_none_or(|o| o.len() != 4) || body.get("v").and_then(Value::as_i64) != Some(1) {
        return auth::v2_error("invalid-media-dto", StatusCode::BAD_REQUEST);
    };
    let scope = field_str(&body, "scope", "home");
    let path = field_str(&body, "path", "");
    let preset = field_str(&body, "preset", "thumbnail");
    let root = match auth::scope_root(&state.config, &user, scope) {
        Ok(v) => v,
        Err(_) => return auth::v2_error("forbidden", StatusCode::FORBIDDEN),
    };
    match media::queue_derivative(&state.config, &user, scope, &root, path, preset) {
        Ok(id) => auth::v2_json(
            StatusCode::ACCEPTED,
            json!({"v":1,"derivative_id":id,"state":"queued","poll_url":format!("/api/v2/media/derivatives/{id}")}),
        ),
        Err(e) => media_error(e),
    }
}

fn snapshot_error(error: anyhow::Error) -> Response {
    let code = error.to_string();
    let status = match code.as_str() {
        "snapshot-not-found"
        | "snapshot-path-not-found"
        | "snapshot-schedule-not-found"
        | "backup-schedule-not-found" => StatusCode::NOT_FOUND,
        "snapshot-limit-reached"
        | "snapshot-schedule-limit"
        | "backup-schedule-limit"
        | "snapshot-integrity-failed"
        | "snapshot-manifest-invalid"
        | "snapshot-staging-integrity-failed"
        | "snapshot-restore-conflict"
        | "snapshot-restore-in-progress"
        | "snapshot-restore-journal-invalid"
        | "snapshot-restore-journal-incomplete"
        | "snapshot-restore-live-integrity-failed"
        | "snapshot-locked"
        | "snapshot-lock-shorten" => StatusCode::CONFLICT,
        "backup-schedule-disabled" => StatusCode::BAD_REQUEST,
        "forbidden" => StatusCode::FORBIDDEN,
        _ => StatusCode::BAD_REQUEST,
    };
    auth::v2_error(&code, status)
}
async fn snapshots_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/snapshots") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let scope = query.get("scope").filter(|s| !s.is_empty()).map(String::as_str);
    if let Some(scope) = scope {
        if auth::scope_root(&state.config, &user, scope).is_err() {
            return auth::v2_error("forbidden", StatusCode::FORBIDDEN);
        }
    }
    match (
        snapshots::list(&state.config, &user, scope),
        snapshots::schedules(&state.config, &user),
        snapshots::health(&state.config, &user),
    ) {
        (Ok(items), Ok(schedules), Ok(health)) => {
            auth::v2_ok(json!({"v":1,"snapshots":items,"schedules":schedules,"health":health}))
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => snapshot_error(e),
    }
}
async fn snapshot_create(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/snapshots") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let scope = field_str(&body, "scope", "home");
    let label = field_str(&body, "label", "");
    match snapshots::create(&state.config, &user, scope, label) {
        Ok(mut v) => {
            v["v"] = json!(1);
            auth::v2_json(StatusCode::CREATED, v)
        }
        Err(e) => snapshot_error(e),
    }
}
async fn snapshot_restore(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/snapshots/restore") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let id = field_str(&body, "id", "");
    match snapshots::restore(&state.config, &user, id) {
        Ok(mut v) => {
            v["v"] = json!(1);
            auth::v2_ok(v)
        }
        Err(e) => snapshot_error(e),
    }
}
async fn snapshot_verify(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/snapshots/verify") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let id = field_str(&body, "id", "");
    match snapshots::verify(&state.config, &user, id) {
        Ok(mut v) => {
            v["v"] = json!(1);
            auth::v2_ok(v)
        }
        Err(e) => snapshot_error(e),
    }
}
async fn snapshot_restore_path(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/snapshots/restore-path") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let id = field_str(&body, "id", "");
    let path = field_str(&body, "path", "");
    match snapshots::restore_path(&state.config, &user, id, path) {
        Ok(mut v) => {
            v["v"] = json!(1);
            auth::v2_ok(v)
        }
        Err(e) => snapshot_error(e),
    }
}
async fn snapshot_schedule(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/snapshots/schedule") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let scope = field_str(&body, "scope", "home");
    let Some(interval) = body.get("interval_seconds").and_then(Value::as_i64) else {
        return auth::v2_error("invalid-snapshot-dto", StatusCode::BAD_REQUEST);
    };
    let Some(keep) = body.get("keep_count").and_then(Value::as_i64) else {
        return auth::v2_error("invalid-snapshot-dto", StatusCode::BAD_REQUEST);
    };
    let enabled = body.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    let lock_days = body.get("lock_days").and_then(Value::as_i64).unwrap_or(0);
    match snapshots::upsert_schedule(&state.config, &user, scope, interval, keep, enabled, lock_days) {
        Ok(mut v) => {
            v["v"] = json!(1);
            auth::v2_ok(v)
        }
        Err(e) => snapshot_error(e),
    }
}
async fn snapshot_lock(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/snapshots/lock") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let id = field_str(&body, "id", "");
    let Some(days) = body.get("days").and_then(Value::as_i64) else {
        return auth::v2_error("invalid-snapshot-lock", StatusCode::BAD_REQUEST);
    };
    match snapshots::lock(&state.config, &user, id, days) {
        Ok(v) => auth::v2_ok(v),
        Err(e) => snapshot_error(e),
    }
}
async fn snapshot_delete(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/snapshots/item") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match snapshots::delete(&state.config, &user, &id) {
        Ok(v) => auth::v2_ok(v),
        Err(e) => snapshot_error(e),
    }
}
async fn snapshot_schedule_delete(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/snapshots/schedule/item") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match snapshots::delete_schedule(&state.config, &user, &id) {
        Ok(v) => auth::v2_ok(v),
        Err(e) => snapshot_error(e),
    }
}
fn require_admin(config: &Config, headers: &HeaderMap, csrf: bool, path: &str) -> Result<auth::SessionUser, Response> {
    let user = auth::authenticate(config, headers, csrf, false, path)?;
    if user.role != "admin" { Err(auth::v2_error("forbidden", StatusCode::FORBIDDEN)) } else { Ok(user) }
}
async fn backups_list(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let _user = match require_admin(&state.config, &headers, false, "/api/v2/admin/backups") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match (
        snapshots::backup_list(&state.config),
        snapshots::restore_list(&state.config),
        snapshots::backup_drill_list(&state.config),
    ) {
        (Ok(schedules), Ok(restores), Ok(drills)) => {
            auth::v2_ok(json!({"v":1,"schedules":schedules,"restores":restores,"drills":drills}))
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => snapshot_error(e),
    }
}
async fn backup_create(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/backups") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let scope = field_str(&body, "scope", "");
    let target = field_str(&body, "target", "");
    let Some(interval) = body.get("interval_seconds").and_then(Value::as_i64) else {
        return auth::v2_error("invalid-backup-dto", StatusCode::BAD_REQUEST);
    };
    let Some(keep) = body.get("keep_count").and_then(Value::as_i64) else {
        return auth::v2_error("invalid-backup-dto", StatusCode::BAD_REQUEST);
    };
    match snapshots::backup_create(&state.config, &user, scope, target, interval, keep) {
        Ok(mut v) => {
            v["v"] = json!(1);
            auth::v2_json(StatusCode::CREATED, v)
        }
        Err(e) => snapshot_error(e),
    }
}
async fn backup_toggle(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/backups/toggle") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let id = field_str(&body, "id", "");
    let Some(enabled) = body.get("enabled").and_then(Value::as_bool) else {
        return auth::v2_error("invalid-backup-dto", StatusCode::BAD_REQUEST);
    };
    match snapshots::backup_toggle(&state.config, &user, id, enabled) {
        Ok(mut v) => {
            v["v"] = json!(1);
            auth::v2_ok(v)
        }
        Err(e) => snapshot_error(e),
    }
}
async fn backup_run(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/backups/run") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let id = field_str(&body, "id", "");
    match snapshots::backup_run_now(&state.config, &user, id) {
        Ok(mut v) => {
            v["v"] = json!(1);
            auth::v2_json(StatusCode::ACCEPTED, v)
        }
        Err(e) => snapshot_error(e),
    }
}
async fn backup_restore(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/backups/restore") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let target = field_str(&body, "target", "");
    let snap = field_str(&body, "snapshot_id", "");
    let mode = field_str(&body, "mode", "");
    match snapshots::restore_request(&state.config, &user, target, snap, mode) {
        Ok(mut v) => {
            v["v"] = json!(1);
            auth::v2_json(StatusCode::ACCEPTED, v)
        }
        Err(e) => snapshot_error(e),
    }
}
async fn backup_drill(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/backups/drill") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let target = field_str(&body, "target", "");
    let snap = field_str(&body, "snapshot_id", "");
    match snapshots::backup_drill_request(&state.config, &user, target, snap) {
        Ok(mut v) => {
            v["v"] = json!(1);
            auth::v2_json(StatusCode::ACCEPTED, v)
        }
        Err(e) => snapshot_error(e),
    }
}
async fn backup_delete(AxumPath(id): AxumPath<String>, State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/backups/item") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match snapshots::backup_delete(&state.config, &user, &id) {
        Ok(v) => auth::v2_ok(v),
        Err(e) => snapshot_error(e),
    }
}
async fn backup_targets_list(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let _user = match require_admin(&state.config, &headers, false, "/api/v2/admin/backup-targets") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut targets = crate::backup_connections::list(&state.config);
    targets.extend(crate::backup_connections::disks(&state.config));
    // An unreadable operator rclone.conf must not hide the locations connected here.
    match backup::rclone_catalog().await {
        Ok(rows) => targets.extend(rows),
        Err(error) => {
            if targets.is_empty() {
                return snapshot_error(error);
            }
            eprintln!("backup.catalog failure=operator-config-unavailable")
        }
    }
    match Ok::<_, anyhow::Error>(targets) {
        Ok(targets) => auth::v2_ok(
            json!({"v":1,"targets":targets,"presets":[{"kind":"google_drive","label":"Google Drive"},{"kind":"nas","label":"다른 NAS / 서버"},{"kind":"object","label":"S3 / Object Storage"},{"kind":"local","label":"외장·마운트 디스크"}]}),
        ),
        Err(e) => snapshot_error(e),
    }
}
async fn recovery_kit_make(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/recovery-kit") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let password = zeroize::Zeroizing::new(field_str(&body, "password", "").to_owned());
    let made = async {
        // A typing mistake must not cost the proof of identity.
        crate::recovery_kit::check_password(&password)?;
        {
            let conn = db::open(&state.config.db)?;
            crate::security_stepup::consume(
                &conn,
                &state.config,
                &user,
                "recovery-kit",
                "",
                field_str(&body, "step_up_token", ""),
            )?;
        }
        crate::recovery_kit::make(&state.config, &user, password).await
    };
    match made.await {
        Ok(kit) => auth::v2_ok(kit),
        Err(error) => {
            let code = error.to_string();
            match code.as_str() {
                "recovery-kit-password-short" => auth::v2_error(&code, StatusCode::BAD_REQUEST),
                "recovery-kit-service-unavailable" => auth::v2_error(&code, StatusCode::SERVICE_UNAVAILABLE),
                "recovery-kit-keys-missing" | "recovery-kit-setting-unusable" | "recovery-kit-connection-missing" => {
                    auth::v2_error(&code, StatusCode::CONFLICT)
                }
                _ if code.contains("step-up") => auth::v2_error(&code, StatusCode::FORBIDDEN),
                _ => {
                    eprintln!("recovery kit: {error:#}");
                    auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR)
                }
            }
        }
    }
}
async fn backup_connection_save(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/backup-connections") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match crate::backup_connections::save(&state.config, &user, &body).await {
        Ok(mut v) => {
            v["v"] = json!(1);
            auth::v2_json(StatusCode::CREATED, v)
        }
        Err(e) => backup_connection_error(e),
    }
}
async fn backup_connection_scan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let _user = match require_admin(&state.config, &headers, true, "/api/v2/admin/backup-connections/scan") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match crate::backup_connections::scan(&body).await {
        Ok(v) => auth::v2_ok(v),
        Err(e) => backup_connection_error(e),
    }
}
async fn backup_connection_google_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/backup-connections/google/start") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match crate::backup_connections::google_start(&user, &body) {
        Ok(v) => auth::v2_ok(v),
        Err(e) => backup_connection_error(e),
    }
}
async fn backup_connection_google_finish(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/backup-connections/google/finish") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match crate::backup_connections::google_finish(&state.config, &user, &body).await {
        Ok(mut v) => {
            v["v"] = json!(1);
            auth::v2_json(StatusCode::CREATED, v)
        }
        Err(e) => backup_connection_error(e),
    }
}
async fn backup_connection_delete(
    AxumPath(name): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/backup-connections/item") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match crate::backup_connections::delete(&state.config, &user, &name) {
        Ok(v) => auth::v2_ok(v),
        Err(e) => backup_connection_error(e),
    }
}
fn backup_connection_error(error: anyhow::Error) -> Response {
    // Internal errors can carry paths or provider text; only stable codes leave the server.
    let code = error.to_string();
    let code = if code.starts_with("backup-")
        && code.len() <= 96
        && code.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b':' | b'_'))
    {
        code
    } else {
        "backup-connection-failed".to_owned()
    };
    let status = match code.as_str() {
        "backup-connection-not-found" => StatusCode::NOT_FOUND,
        "backup-connection-in-use" | "backup-connection-limit" | "backup-connection-location-changed" => {
            StatusCode::CONFLICT
        }
        _ => StatusCode::BAD_REQUEST,
    };
    auth::v2_error(&code, status)
}
async fn backup_target_probe(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let _user = match require_admin(&state.config, &headers, true, "/api/v2/admin/backup-targets/probe") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let target = field_str(&body, "target", "");
    match backup::rclone_probe(target).await {
        Ok(mut v) => {
            v["v"] = json!(1);
            auth::v2_ok(v)
        }
        Err(e) => snapshot_error(e),
    }
}

fn vault_error(error: anyhow::Error) -> Response {
    let code = error.to_string();
    let status = match code.as_str() {
        "vault-not-found" | "vault-item-not-found" | "vault-thumbnail-not-found" => StatusCode::NOT_FOUND,
        "vault-name-conflict"
        | "vault-item-conflict"
        | "vault-item-expired"
        | "vault-item-incomplete"
        | "vault-item-not-uploading"
        | "vault-part-conflict"
        | "vault-part-busy"
        | "vault-part-hash-mismatch" => StatusCode::CONFLICT,
        "quota-exceeded"
        | "appliance-quota-exceeded"
        | "folder-quota-exceeded"
        | "group-quota-exceeded"
        | "shared-quota-exceeded" => StatusCode::INSUFFICIENT_STORAGE,
        "vault-storage-invalid" | "vault-publish-failed" | "vault-delete-cleanup-failed" => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
        _ if !is_public_code(&code) => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::BAD_REQUEST,
    };
    // IO and database faults carry free text. They are server faults, so log the
    // chain for operators and return a plain 500 instead of a misleading 400.
    if !is_public_code(&code) {
        eprintln!("vault failed: {error:#}");
        return auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR);
    }
    auth::v2_error(&code, status)
}
fn is_public_code(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 80
        && code.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}
fn vault_user(config: &Config, headers: &HeaderMap, csrf: bool, path: &str) -> Result<auth::SessionUser, Response> {
    let user = auth::authenticate(config, headers, csrf, true, path)?;
    if user.guest { Err(auth::v2_error("forbidden", StatusCode::FORBIDDEN)) } else { Ok(user) }
}
fn vault_upload_user(
    config: &Config,
    headers: &HeaderMap,
    csrf: bool,
    path: &str,
) -> Result<auth::SessionUser, Response> {
    let user = auth::authenticate_upload(config, headers, csrf, path)?;
    if user.guest { Err(auth::v2_error("forbidden", StatusCode::FORBIDDEN)) } else { Ok(user) }
}
async fn vault_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match vault_user(&state.config, &headers, false, "/api/v2/vault") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let paged = query.get("paged").is_some_and(|value| value == "1");
    let summary = query.get("summary").is_some_and(|value| value == "1");
    let vault_id = query.get("vault_id").cloned().unwrap_or_default();
    let limit = query.get("limit").and_then(|value| value.parse::<u64>().ok()).unwrap_or(96);
    let cursor = query.get("cursor").cloned().unwrap_or_default();
    let config = Arc::clone(&state.config);
    let result = tokio::task::spawn_blocking(move || {
        if paged {
            vault::listing_page(&config, &user, &vault_id, limit, &cursor)
        } else if summary {
            vault::listing_summary(&config, &user)
        } else {
            vault::listing(&config, &user)
        }
    })
    .await;
    match result {
        Ok(Ok(mut v)) => {
            v["v"] = json!(1);
            auth::v2_ok(v)
        }
        Ok(Err(e)) => vault_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn vault_create(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match vault_user(&state.config, &headers, true, "/api/v2/vault") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || vault::create_folder(&config, &user, &body)).await {
        Ok(Ok(v)) => auth::v2_json(StatusCode::CREATED, v),
        Ok(Err(e)) => vault_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn vault_rename(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match vault_user(&state.config, &headers, true, "/api/v2/vault/rename") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || vault::rename_folder(&config, &user, &id, &body)).await {
        Ok(Ok(v)) => auth::v2_ok(v),
        Ok(Err(e)) => vault_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn vault_delete_folder(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let user = match vault_user(&state.config, &headers, true, "/api/v2/vault/delete") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || vault::delete_folder(&config, &user, &id)).await {
        Ok(Ok(v)) => auth::v2_ok(v),
        Ok(Err(e)) => vault_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn vault_item_create(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match vault_upload_user(&state.config, &headers, true, "/api/v2/vault/items") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || vault::create_item(&config, &user, &body)).await {
        Ok(Ok(v)) => auth::v2_json(StatusCode::CREATED, v),
        Ok(Err(e)) => vault_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn vault_item_status(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let user = match vault_upload_user(&state.config, &headers, false, "/api/v2/vault/items/upload-status") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || vault::upload_status(&config, &user, &id)).await {
        Ok(Ok(v)) => auth::v2_ok(v),
        Ok(Err(e)) => vault_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn vault_item_complete(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(_body): Json<Value>,
) -> Response {
    let user = match vault_upload_user(&state.config, &headers, true, "/api/v2/vault/items/complete") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || vault::complete(&config, &user, &id)).await {
        Ok(Ok(v)) => auth::v2_ok(v),
        Ok(Err(e)) => vault_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn vault_item_metadata(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match vault_user(&state.config, &headers, true, "/api/v2/vault/items/metadata") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || vault::metadata(&config, &user, &id, &body)).await {
        Ok(Ok(v)) => auth::v2_ok(v),
        Ok(Err(e)) => vault_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn vault_items_metadata_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match vault_user(&state.config, &headers, true, "/api/v2/vault/items/metadata-batch") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || vault::metadata_batch(&config, &user, &body)).await {
        Ok(Ok(v)) => auth::v2_ok(v),
        Ok(Err(e)) => vault_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn vault_item_move(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match vault_user(&state.config, &headers, true, "/api/v2/vault/items/move") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || vault::move_item(&config, &user, &id, &body)).await {
        Ok(Ok(v)) => auth::v2_ok(v),
        Ok(Err(e)) => vault_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn vault_item_get(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    let user = match vault_user(&state.config, &headers, false, "/api/v2/vault/items/item") {
        Ok(v) => v,
        Err(r) => return r,
    };
    vault::serve_file(&state.config, &user, &id, false, &headers, method == Method::HEAD).await
}
async fn vault_thumb_get(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    let user = match vault_user(&state.config, &headers, false, "/api/v2/vault/items/thumbnail") {
        Ok(v) => v,
        Err(r) => return r,
    };
    vault::serve_file(&state.config, &user, &id, true, &headers, method == Method::HEAD).await
}
async fn vault_item_put(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Body,
) -> Response {
    let user = match vault_upload_user(&state.config, &headers, true, "/api/v2/vault/items/item") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(index) = query.get("part").and_then(|v| v.parse::<u64>().ok()) else {
        return auth::v2_error("invalid-vault-part", StatusCode::BAD_REQUEST);
    };
    match vault::put_part(&state.config, &user, &id, index, &headers, body).await {
        Ok(v) => auth::v2_ok(v),
        Err(e) => vault_error(e),
    }
}
async fn vault_thumb_put(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let user = match vault_upload_user(&state.config, &headers, true, "/api/v2/vault/items/thumbnail") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match vault::put_thumbnail(&state.config, &user, &id, &headers, body).await {
        Ok(v) => auth::v2_ok(v),
        Err(e) => vault_error(e),
    }
}
async fn vault_thumb_claim(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(_body): Json<Value>,
) -> Response {
    let user = match vault_upload_user(&state.config, &headers, true, "/api/v2/vault/items/thumbnail") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || vault::claim_thumbnail(&config, &user, &id)).await {
        Ok(Ok(v)) => auth::v2_ok(v),
        Ok(Err(e)) => vault_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn vault_item_delete(
    AxumPath(id): AxumPath<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let user = match vault_upload_user(&state.config, &headers, true, "/api/v2/vault/items/item") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || vault::delete_item(&config, &user, &id)).await {
        Ok(Ok(v)) => auth::v2_ok(v),
        Ok(Err(e)) => vault_error(e),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn file_action_get(
    State(state): State<AppState>,
    AxumPath(action): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let config = Arc::clone(&state.config);
    let path = format!("/api/v2/files/{action}");
    match tokio::task::spawn_blocking(move || control::get(&config, &headers, &path, &query)).await {
        Ok(response) => response,
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn file_metadata_patch(
    State(state): State<AppState>,
    AxumPath(path): AxumPath<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || control::patch_metadata(&config, &headers, &path, &body)).await {
        Ok(response) => response,
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn control_get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    uri: Uri,
) -> Response {
    let config = Arc::clone(&state.config);
    let path = uri.path().to_owned();
    match tokio::task::spawn_blocking(move || control::get(&config, &headers, &path, &query)).await {
        Ok(response) => response,
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn control_post(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: Uri,
    Json(body): Json<Value>,
) -> Response {
    let config = Arc::clone(&state.config);
    let remote = auth::remote_ip(peer, &headers, &config);
    let path = uri.path().to_owned();
    if matches!(
        path.as_str(),
        "/api/v2/signup"
            | "/api/v2/security/reauth"
            | "/api/v2/passkeys/reauth"
            | "/api/v2/security/totp/enroll"
            | "/api/v2/security/totp/confirm"
            | "/api/v2/security/totp/disable"
    ) {
        return auth::bounded_auth(move || Ok(control::post(&config, &headers, &path, &body, remote))).await;
    }
    match tokio::task::spawn_blocking(move || control::post(&config, &headers, &path, &body, remote)).await {
        Ok(response) => response,
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn control_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    uri: Uri,
) -> Response {
    let config = Arc::clone(&state.config);
    let path = uri.path().to_owned();
    match tokio::task::spawn_blocking(move || control::delete(&config, &headers, &path, &query)).await {
        Ok(response) => response,
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

fn comments_error(error: anyhow::Error) -> Response {
    let code = error.to_string();
    let (status, public) = match code.as_str() {
        "invalid-comment-body" | "invalid-comment-target" => (StatusCode::BAD_REQUEST, code.as_str()),
        "comment-parent-not-found" | "comment-not-found" | "not-found" => (StatusCode::NOT_FOUND, "comment-not-found"),
        "comment-deleted" => (StatusCode::CONFLICT, "comment-deleted"),
        "forbidden" | "guest-scope-forbidden" => (StatusCode::FORBIDDEN, "forbidden"),
        _ => (StatusCode::BAD_REQUEST, "comment-operation-failed"),
    };
    auth::v2_error(public, status)
}

async fn comments_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/comments") {
        Ok(user) => user,
        Err(response) => return response,
    };
    let scope = query.get("scope").cloned().unwrap_or_else(|| "home".into());
    let path = query.get("path").cloned().unwrap_or_default();
    let cursor = query.get("cursor").and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let limit = query.get("limit").and_then(|v| v.parse::<usize>().ok()).unwrap_or(100);
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || comments::list(&config, &user, &scope, &path, cursor, limit)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => comments_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn comments_create(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/comments") {
        Ok(user) => user,
        Err(response) => return response,
    };
    if body.get("v").and_then(Value::as_i64) != Some(1) {
        return auth::v2_error("invalid-comment-dto", StatusCode::BAD_REQUEST);
    }
    let scope = field_str(&body, "scope", "home").to_owned();
    let path = field_str(&body, "path", "").to_owned();
    let text = field_str(&body, "body", "").to_owned();
    let parent = body.get("parent_id").and_then(Value::as_str).map(ToOwned::to_owned);
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || comments::create(&config, &user, &scope, &path, &text, parent.as_deref()))
        .await
    {
        Ok(Ok(value)) => auth::v2_json(StatusCode::CREATED, value),
        Ok(Err(error)) => comments_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn comments_update(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/comments/item") {
        Ok(user) => user,
        Err(response) => return response,
    };
    if body.get("v").and_then(Value::as_i64) != Some(1) {
        return auth::v2_error("invalid-comment-dto", StatusCode::BAD_REQUEST);
    }
    let text = field_str(&body, "body", "").to_owned();
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || comments::update(&config, &user, &id, &text)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => comments_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn comments_delete(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/comments/item") {
        Ok(user) => user,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || comments::delete(&config, &user, &id)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => comments_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn mentions_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/mentions") {
        Ok(user) => user,
        Err(response) => return response,
    };
    let cursor = query.get("cursor").and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let limit = query.get("limit").and_then(|v| v.parse::<usize>().ok()).unwrap_or(100);
    let unread = query.get("unread").is_some_and(|v| matches!(v.as_str(), "1" | "true" | "yes"));
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || comments::inbox(&config, &user, cursor, limit, unread)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => comments_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn mentions_read(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/mentions/read") {
        Ok(user) => user,
        Err(response) => return response,
    };
    if body.get("v").and_then(Value::as_i64) != Some(1) {
        return auth::v2_error("invalid-mention-dto", StatusCode::BAD_REQUEST);
    }
    let id = body.get("comment_id").and_then(Value::as_str).map(ToOwned::to_owned);
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || comments::mark_read(&config, &user, id.as_deref())).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => comments_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn pim_well_known_caldav(_question: Bytes) -> Response {
    pimdav::well_known("caldav")
}
// ---- OCM federation -------------------------------------------------------
/// Public OCM discovery. Unauthenticated by protocol design; it exposes only
/// capability metadata and no user or peer data.
async fn ocm_discovery(State(state): State<AppState>) -> Response {
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || federation::discovery_document(&config)).await {
        Ok(value) => {
            let mut response = auth::v2_ok(value);
            response.headers_mut().insert("cache-control", HeaderValue::from_static("public, max-age=300"));
            response
        }
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
/// POST /ocm/shares. Authenticated by peer allowlist inside receive_share, not
/// by session, because OCM senders are remote servers.
async fn ocm_receive_share(State(state): State<AppState>, body: Bytes) -> Response {
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    if body.len() > federation::PAYLOAD_MAX {
        return auth::v2_error("federation-payload-too-large", StatusCode::PAYLOAD_TOO_LARGE);
    }
    let Ok(value) = serde_json::from_slice::<Value>(&body) else {
        return auth::v2_error("federation-invalid-payload", StatusCode::BAD_REQUEST);
    };
    let config = Arc::clone(&state.config);
    let len = body.len();
    match tokio::task::spawn_blocking(move || federation::receive_share(&config, &value, len)).await {
        Ok(Ok(value)) => auth::v2_json(StatusCode::CREATED, value),
        Ok(Err(error)) => federation_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn ocm_invite_accepted(State(state): State<AppState>, body: Bytes) -> Response {
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    if body.len() > federation::PAYLOAD_MAX {
        return auth::v2_error("federation-payload-too-large", StatusCode::PAYLOAD_TOO_LARGE);
    }
    let Ok(value) = serde_json::from_slice::<Value>(&body) else {
        return auth::v2_error("federation-invalid-payload", StatusCode::BAD_REQUEST);
    };
    let config = Arc::clone(&state.config);
    let len = body.len();
    match tokio::task::spawn_blocking(move || federation::invite_accepted(&config, &value, len)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => federation_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
/// Map federation failures to statuses without leaking which peers or accounts
/// exist: unknown peer, unknown recipient and bad secret all read as refusals.
fn federation_error(error: anyhow::Error) -> Response {
    // Error strings are stable machine codes, sometimes with a ":detail" tail.
    // Take the leading code token and keep the rest for the log only.
    let full = error.to_string();
    let code = full.split([' ', '\n']).next().filter(|value| !value.is_empty()).unwrap_or("federation-error");
    let head = code.split(':').next().unwrap_or(code);
    let status = match head {
        "federation-disabled" => StatusCode::NOT_FOUND,
        "forbidden" | "federation-peer-inbound-disabled" | "federation-peer-outbound-disabled" => StatusCode::FORBIDDEN,
        "federation-peer-unknown"
        | "federation-recipient-unknown"
        | "not-found"
        | "federation-invite-unknown"
        | "federation-share-unknown" => StatusCode::NOT_FOUND,
        "federation-share-gone" => StatusCode::GONE,
        "federation-file-not-ready" => StatusCode::SERVICE_UNAVAILABLE,
        "federation-file-refused" => StatusCode::UNPROCESSABLE_ENTITY,
        "federation-peer-unreachable"
        | "federation-peer-failed"
        | "federation-peer-answer-invalid"
        | "federation-listing-too-large" => StatusCode::BAD_GATEWAY,
        "federation-payload-too-large" => StatusCode::PAYLOAD_TOO_LARGE,
        "federation-share-unauthorized" => StatusCode::UNAUTHORIZED,
        "federation-invite-consumed" | "federation-invite-expired" => StatusCode::CONFLICT,
        // Shared path/validation vocabulary from paths::safe_path and friends.
        // A peer probing outside its share is a bad request, not a server fault.
        "invalid-path" | "path-outside-root" | "invalid-scope" => StatusCode::BAD_REQUEST,
        "guest-scope-forbidden" => StatusCode::FORBIDDEN,
        "user-not-found" => StatusCode::NOT_FOUND,
        value if value.starts_with("federation-") => StatusCode::BAD_REQUEST,
        // Anything not in the federation vocabulary is an internal fault, and
        // its text must not be echoed back to a remote caller.
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    if status == StatusCode::INTERNAL_SERVER_ERROR {
        eprintln!("federation failed: {error:#}");
        return auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR);
    }
    // Log the full chain so operators can see why discovery or delivery failed.
    eprintln!("federation refused ({}): {error:#}", status.as_u16());
    auth::v2_error(head, status)
}
async fn federation_peers_get(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let _admin = match require_admin(&state.config, &headers, false, "/api/v2/admin/federation/peers") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || federation::list_peers(&config)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => federation_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn federation_peers_post(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let admin = match require_admin(&state.config, &headers, true, "/api/v2/admin/federation/peers") {
        Ok(value) => value,
        Err(response) => return response,
    };
    match federation::upsert_peer(&state.config, &admin, &body).await {
        Ok(value) => auth::v2_json(StatusCode::CREATED, value),
        Err(error) => federation_error(error),
    }
}
async fn federation_peer_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(domain): AxumPath<String>,
) -> Response {
    let admin = match require_admin(&state.config, &headers, true, "/api/v2/admin/federation/peers") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || federation::remove_peer(&config, &admin, &domain)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => federation_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn federation_outgoing_get(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, false, "/api/v2/federation/shares") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || federation::list_outgoing(&config, &user)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => federation_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn federation_outgoing_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, false, "/api/v2/federation/shares") {
        Ok(value) => value,
        Err(response) => return response,
    };
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    match federation::create_outgoing(&state.config, &user, &body).await {
        Ok(value) => auth::v2_json(StatusCode::CREATED, value),
        Err(error) => federation_error(error),
    }
}
async fn federation_outgoing_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, false, "/api/v2/federation/shares") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || federation::revoke_outgoing(&config, &user, &id)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => federation_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn federation_incoming_get(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, false, "/api/v2/federation/incoming") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || federation::list_incoming(&config, &user)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => federation_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn federation_incoming_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, false, "/api/v2/federation/incoming") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let Some(accept) = body.get("accept").and_then(Value::as_bool) else {
        return auth::v2_error("invalid-federation-request", StatusCode::BAD_REQUEST);
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || federation::respond_incoming(&config, &user, &id, accept)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => federation_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
#[derive(Deserialize)]
struct InsideShare {
    #[serde(default)]
    path: String,
}
/// What another NAS shared with this person: a folder of it, or the bytes of one file.
async fn federation_incoming_open(
    state: AppState,
    headers: HeaderMap,
    id: String,
    path: String,
    file: bool,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, false, "/api/v2/federation/incoming") {
        Ok(user) => user,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    let remote = match tokio::task::spawn_blocking(move || federation_open::remote(&config, &user, &id)).await {
        Ok(Ok(value)) => value,
        Ok(Err(error)) => return federation_error(error),
        Err(_) => return auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    };
    let answer = if file {
        federation_open::download(&remote, &path, &headers).await
    } else {
        federation_open::list(&remote, &path).await.map(auth::v2_ok)
    };
    answer.unwrap_or_else(federation_error)
}
async fn federation_incoming_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<InsideShare>,
) -> Response {
    federation_incoming_open(state, headers, id, query.path, false).await
}
async fn federation_incoming_file(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<InsideShare>,
) -> Response {
    federation_incoming_open(state, headers, id, query.path, true).await
}
async fn federation_invites_get(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, false, "/api/v2/federation/invites") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || federation::list_invites(&config, &user)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => federation_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn federation_invites_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, false, "/api/v2/federation/invites") {
        Ok(value) => value,
        Err(response) => return response,
    };
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || federation::create_invite(&config, &user, &body)).await {
        Ok(Ok(value)) => auth::v2_json(StatusCode::CREATED, value),
        Ok(Err(error)) => federation_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

/// OCM data plane: GET/HEAD/PROPFIND on /ocm/dav/{providerId}/{path}.
///
/// A remote peer authenticates with the sharedSecret it was given, not a shNAS
/// session. Read-only by design: OCM write-back is not implemented, so mutating
/// methods are refused rather than silently ignored.
async fn ocm_dav(
    State(state): State<AppState>,
    method: Method,
    AxumPath((provider_id, path)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    ocm_dav_inner(state, method, provider_id, path, headers).await
}

/// Share root, where no sub-path is present.
async fn ocm_dav_root(
    State(state): State<AppState>,
    method: Method,
    AxumPath(provider_id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    ocm_dav_inner(state, method, provider_id, String::new(), headers).await
}

async fn ocm_dav_inner(
    state: AppState,
    method: Method,
    provider_id: String,
    path: String,
    headers: HeaderMap,
) -> Response {
    let Some(secret) = federation::present_secret(headers.get("authorization").and_then(|v| v.to_str().ok())) else {
        let mut response = auth::v2_error("federation-share-unauthorized", StatusCode::UNAUTHORIZED);
        response.headers_mut().insert("www-authenticate", HeaderValue::from_static("Basic realm=\"shNAS OCM\""));
        return response;
    };
    if !matches!(method.as_str(), "GET" | "HEAD" | "PROPFIND" | "OPTIONS") {
        return auth::v2_error("federation-read-only", StatusCode::METHOD_NOT_ALLOWED);
    }
    let config = Arc::clone(&state.config);
    let resolved = tokio::task::spawn_blocking(move || {
        let grant = federation::authorize_outgoing(&config, &provider_id, &secret)?;
        let target = federation::resolve_in_grant(&grant, &path)?;
        let metadata = std::fs::symlink_metadata(&target)?;
        anyhow::Ok((grant, target, metadata.is_dir()))
    })
    .await;
    let (grant, target, is_dir) = match resolved {
        Ok(Ok(value)) => value,
        Ok(Err(error)) => return federation_error(error),
        Err(_) => return auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    };
    if method == Method::OPTIONS {
        let mut response = StatusCode::NO_CONTENT.into_response();
        response.headers_mut().insert("dav", HeaderValue::from_static("1"));
        response.headers_mut().insert("allow", HeaderValue::from_static("OPTIONS, GET, HEAD, PROPFIND"));
        auth::apply_common_headers(response.headers_mut());
        return response;
    }
    if method.as_str() == "PROPFIND" {
        let depth = headers.get("depth").and_then(|v| v.to_str().ok()).unwrap_or("1").to_ascii_lowercase();
        if depth == "infinity" {
            return auth::v2_error("federation-depth-infinity-refused", StatusCode::FORBIDDEN);
        }
        let base = format!("/ocm/dav/{}", grant.id);
        let body = match tokio::task::spawn_blocking(move || {
            federation::propfind_body(&grant, &target, is_dir, &depth, &base)
        })
        .await
        {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => return federation_error(error),
            Err(_) => return auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
        };
        let mut response = (StatusCode::MULTI_STATUS, body).into_response();
        response.headers_mut().insert("content-type", HeaderValue::from_static("application/xml; charset=utf-8"));
        response.headers_mut().insert("dav", HeaderValue::from_static("1"));
        auth::apply_common_headers(response.headers_mut());
        return response;
    }
    if is_dir {
        return auth::v2_error("federation-is-collection", StatusCode::METHOD_NOT_ALLOWED);
    }
    let label = target.file_name().and_then(|v| v.to_str()).unwrap_or("download").to_owned();
    let Ok(relative) = files::rel(&target, &grant.scope_root) else {
        return auth::v2_error("not-found", StatusCode::NOT_FOUND);
    };
    // As with share links, only the scanned copy leaves this server.
    match crate::public_files::open_async(&state.config, &grant.namespace, &relative).await {
        Ok(artifact) => attachment(crate::public_files::serve(artifact, &label, &headers, &method, None).await, &label),
        Err(response) => response,
    }
}
async fn pim_well_known_carddav(_question: Bytes) -> Response {
    pimdav::well_known("carddav")
}
async fn pim_dav(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    pimdav::handle(Arc::clone(&state.config), peer, method, uri, headers, body).await
}
async fn pim_collections_get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/pim/collections") {
        Ok(user) => user,
        Err(response) => return response,
    };
    let kind = query.get("kind").cloned();
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || pimdav::api_collections(&config, &user, kind.as_deref())).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn pim_collections_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<pimdav::CollectionRequest>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/pim/collections") {
        Ok(user) => user,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || pimdav::api_create_collection(&config, &user, body)).await {
        Ok(Ok(value)) => auth::v2_json(StatusCode::CREATED, value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn pim_collection_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/pim/collections/item") {
        Ok(user) => user,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || pimdav::api_delete_collection(&config, &user, &id)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn pim_objects_get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/pim/objects") {
        Ok(user) => user,
        Err(response) => return response,
    };
    let collection = query.get("collection_id").cloned().unwrap_or_default();
    let from = query.get("from").and_then(|value| value.parse::<i64>().ok());
    let to = query.get("to").and_then(|value| value.parse::<i64>().ok());
    let needle = query.get("q").cloned();
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || {
        pimdav::api_objects(&config, &user, &collection, from, to, needle.as_deref())
    })
    .await
    {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn pim_event_upsert(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<pimdav::EventRequest>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/pim/events") {
        Ok(user) => user,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || pimdav::api_upsert_event(&config, &user, body)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn pim_contact_upsert(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<pimdav::ContactRequest>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/pim/contacts") {
        Ok(user) => user,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || pimdav::api_upsert_contact(&config, &user, body)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn pim_object_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/pim/objects/item") {
        Ok(user) => user,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || pimdav::api_delete_object(&config, &user, &id)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn static_asset(
    State(state): State<AppState>,
    AxumPath(path): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    if path.is_empty()
        || path.starts_with('/')
        || path
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.') || part.contains('\\') || part.contains('\0'))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(root) = tokio_fs::canonicalize(&state.config.static_root).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(target) = tokio_fs::canonicalize(root.join(&path)).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !target.starts_with(&root) {
        return StatusCode::NOT_FOUND.into_response();
    }
    for suffix in ["gz", "br"] {
        if let Ok(sidecar) = tokio_fs::canonicalize(root.join(format!("{path}.{suffix}"))).await {
            if !sidecar.starts_with(&root) {
                return StatusCode::NOT_FOUND.into_response();
            }
        }
    }
    let encoded = path
        .split('/')
        .map(|p| percent_encoding::utf8_percent_encode(p, percent_encoding::NON_ALPHANUMERIC).to_string())
        .collect::<Vec<_>>()
        .join("/");
    let Ok(mut request) = axum::http::Request::builder().method(method).uri(format!("/{encoded}")).body(Body::empty())
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    *request.headers_mut() = headers;
    let mut service = tower_http::services::ServeDir::new(&root)
        .append_index_html_on_directories(false)
        .precompressed_gzip()
        .precompressed_br()
        .with_buf_chunk_size(128 * 1024);
    let mut response = match service.try_call(request).await {
        Ok(response) => response.map(Body::new),
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };
    auth::apply_common_headers(response.headers_mut());
    response.headers_mut().insert("vary", HeaderValue::from_static("Accept-Encoding"));
    let viewer = match path.as_str() {
        "hwp-preview.html" => Some(false),
        "rhwp-studio-r186.html" | "vendor/rhwp/index.html" => Some(true),
        _ => None,
    };
    if let Some(inline_style) = viewer {
        auth::embedded_viewer_headers(response.headers_mut(), inline_style);
        response.headers_mut().insert("cache-control", HeaderValue::from_static("no-store"));
    } else if path == "sw.js" && (response.status().is_success() || response.status() == StatusCode::NOT_MODIFIED) {
        response.headers_mut().insert("service-worker-allowed", HeaderValue::from_static("/"));
        response.headers_mut().insert("cache-control", HeaderValue::from_static("no-cache"));
    } else if (response.status().is_success() || response.status() == StatusCode::NOT_MODIFIED)
        && query.get("v").is_some_and(|v| !v.is_empty())
    {
        response.headers_mut().insert("cache-control", HeaderValue::from_static("public, max-age=31536000, immutable"));
    } else {
        response.headers_mut().insert("cache-control", HeaderValue::from_static("public, max-age=3600"));
    }
    response
}

/// Compress API JSON (folder listings, search results, audit logs) when the client accepts it.
/// Only `application/json` bodies over 1 KiB qualify: file downloads, ranges, media and the
/// precompressed static assets keep their exact bytes and Content-Length.
fn json_compression() -> tower_http::compression::CompressionLayer<impl tower_http::compression::Predicate + Clone> {
    use tower_http::compression::{CompressionLayer, Predicate, predicate::SizeAbove};
    let json = |_status: StatusCode,
                _version: axum::http::Version,
                headers: &HeaderMap,
                _extensions: &axum::http::Extensions| {
        headers
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("application/json"))
    };
    CompressionLayer::new()
        .no_deflate()
        .quality(tower_http::CompressionLevel::Fastest)
        .compress_when(SizeAbove::new(1024).and(json))
}

fn spawn_maintenance_reconciler(config: Arc<Config>) {
    tokio::spawn(async move {
        let mut interval = time::interval(Duration::from_secs(60));
        loop {
            editors::cleanup_office_sources();
            if lifecycle::is_read_only(&config) {
                interval.tick().await;
                continue;
            }
            let current = Arc::clone(&config);
            match tokio::task::spawn_blocking(move || {
                let _ = crate::antivirus::cleanup_artifacts(&current);
                let _ = crate::derivative_cache::cleanup(&current);
                let _ = crate::sync_feed::maintenance(&current);
                let uploads = uploads::reconcile_upload_sessions(&current);
                let vault = vault::sweep(&current);
                (uploads, vault)
            })
            .await
            {
                Ok((Err(error), vault_result)) => {
                    eprintln!("upload reconciliation failed: {error:#}");
                    if let Err(vault_error) = vault_result {
                        eprintln!("vault reconciliation failed: {vault_error:#}");
                    }
                }
                Ok((Ok(()), Err(error))) => eprintln!("vault reconciliation failed: {error:#}"),
                Ok((Ok(()), Ok(removed))) => {
                    if removed > 0 {
                        eprintln!("vault reconciliation removed {removed} expired upload(s)");
                    }
                }
                Err(error) => eprintln!("maintenance reconciliation task failed: {error:#}"),
            }
            interval.tick().await;
        }
    });
}
async fn assetlinks(State(state): State<AppState>) -> Response {
    serve_static(&state.config.static_root.join(".well-known/assetlinks.json"), true).await
}
async fn root(State(state): State<AppState>) -> Response {
    serve_static(&state.config.static_root.join("index.html"), true).await
}
async fn office_page(State(state): State<AppState>) -> Response {
    serve_static(&state.config.static_root.join("office.html"), true).await
}
async fn text_page(State(state): State<AppState>) -> Response {
    serve_static(&state.config.static_root.join("text.html"), true).await
}
async fn hwp_page(State(state): State<AppState>) -> Response {
    serve_static(&state.config.static_root.join("hwp.html"), true).await
}
async fn hwp_preview_page(State(state): State<AppState>) -> Response {
    serve_static(&state.config.static_root.join("hwp-preview.html"), true).await
}
async fn serve_static(path: &PathBuf, no_store: bool) -> Response {
    match tokio_fs::read(path).await {
        Ok(body) => {
            let mime = mime_guess::from_path(path).first_raw().unwrap_or("application/octet-stream");
            let mut response = Response::new(Body::from(body));
            *response.status_mut() = StatusCode::OK;
            response.headers_mut().insert(
                "content-type",
                HeaderValue::from_str(mime).unwrap_or(HeaderValue::from_static("application/octet-stream")),
            );
            auth::apply_common_headers(response.headers_mut());
            if no_store {
                response.headers_mut().insert("cache-control", HeaderValue::from_static("no-store"));
            } else {
                response.headers_mut().insert("cache-control", HeaderValue::from_static("public, max-age=3600"));
            }
            response
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn google_calendar_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user =
        match auth::authenticate(&state.config, &headers, false, true, "/api/v2/integrations/google-calendar/status") {
            Ok(value) => value,
            Err(response) => return response,
        };
    match crate::google_calendar::status(&state.config, &user) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}
async fn google_calendar_connect(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user =
        match auth::authenticate(&state.config, &headers, true, true, "/api/v2/integrations/google-calendar/connect") {
            Ok(value) => value,
            Err(response) => return response,
        };
    match crate::google_calendar::connect_url(&state.config, &user) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}
async fn google_calendar_disconnect(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match auth::authenticate(
        &state.config,
        &headers,
        true,
        true,
        "/api/v2/integrations/google-calendar/disconnect",
    ) {
        Ok(value) => value,
        Err(response) => return response,
    };
    match crate::google_calendar::disconnect(&state.config, &user).await {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}
async fn google_calendar_sync(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user =
        match auth::authenticate(&state.config, &headers, true, true, "/api/v2/integrations/google-calendar/sync") {
            Ok(value) => value,
            Err(response) => return response,
        };
    match crate::google_calendar::sync_user(&state.config, &user).await {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}
async fn google_calendar_callback(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let state_value = query.get("state").map(String::as_str).unwrap_or("");
    let code = query.get("code").map(String::as_str).unwrap_or("");
    let denied = query.get("error").is_some();
    if denied {
        return axum::response::Redirect::to("/?page=calendar&google_calendar=denied").into_response();
    }
    match crate::google_calendar::complete_oauth(&state.config, state_value, code).await {
        Ok(owner) => {
            let config = Arc::clone(&state.config);
            tokio::spawn(async move {
                let _ = crate::google_calendar::sync_owner(&config, &owner, true).await;
            });
            axum::response::Redirect::to("/?page=calendar&google_calendar=connected").into_response()
        }
        Err(error) => {
            eprintln!(
                "google-calendar oauth callback failed: {}",
                error.to_string().split(':').next().unwrap_or("oauth-failed")
            );
            axum::response::Redirect::to("/?page=calendar&google_calendar=error").into_response()
        }
    }
}

fn sync_dto_scope(body: &Value, legacy_fields: usize) -> Result<(i64, String)> {
    let object = body.as_object().context("invalid-sync-request")?;
    let version = body.get("v").and_then(Value::as_i64).context("invalid-sync-request")?;
    match version {
        1 if object.len() == legacy_fields => Ok((1, "home".to_owned())),
        2 if object.len() == legacy_fields + 1 => {
            Ok((2, body.get("scope").and_then(Value::as_str).context("invalid-sync-request")?.to_owned()))
        }
        _ => bail!("invalid-sync-request"),
    }
}
fn sync_decimal(raw: &str) -> Option<i64> {
    if raw.is_empty()
        || raw.len() > 19
        || !raw.bytes().all(|b| b.is_ascii_digit())
        || (raw.len() > 1 && raw.starts_with('0'))
    {
        return None;
    }
    raw.parse::<i64>().ok()
}
fn sync_revision(body: &Value, version: i64, minimum: i64) -> Result<i64> {
    let value = body.get("expected_revision").context("invalid-sync-request")?;
    let revision = match version {
        1 => value.as_i64(),
        2 => value.as_str().and_then(sync_decimal),
        _ => None,
    }
    .context("invalid-sync-request")?;
    if revision < minimum {
        bail!("invalid-sync-request")
    };
    Ok(revision)
}
async fn sync_capabilities_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match sync_api_user(&state.config, &headers, false, "/api/v2/sync/capabilities") {
        Ok(value) => value,
        Err(response) => return response,
    };
    match sync_tokens::capabilities(&state.config, &user) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}
async fn sync_changes_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match sync_api_user(&state.config, &headers, false, "/api/v2/sync/changes") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let scope = query.get("scope").cloned().unwrap_or_else(|| "home".into());
    let version = match query.get("v").map(String::as_str) {
        None | Some("1") => 1,
        Some("2") => 2,
        _ => return api_error(anyhow::anyhow!("invalid-sync-request")),
    };
    let limit = match query.get("limit") {
        Some(v) => match v.parse::<i64>() {
            Ok(n) if n > 0 => n,
            _ => return api_error(anyhow::anyhow!("invalid-sync-request")),
        },
        None => 500,
    };
    let prefix = query.get("path").cloned().unwrap_or_default();
    let config = Arc::clone(&state.config);
    let cursor = query.get("cursor").cloned().unwrap_or_default();
    let result = if version == 2 {
        tokio::task::spawn_blocking(move || sync_catalog::changes_v2(&config, &user, &scope, &cursor, limit, &prefix))
            .await
    } else {
        let cursor = if cursor.is_empty() {
            0
        } else {
            match cursor.parse::<i64>() {
                Ok(value) if value >= 0 => value,
                _ => return api_error(anyhow::anyhow!("invalid-sync-request")),
            }
        };
        let bootstrap = match query.get("bootstrap").map(String::as_str) {
            None | Some("0") => false,
            Some("1") => true,
            _ => return api_error(anyhow::anyhow!("invalid-sync-request")),
        };
        tokio::task::spawn_blocking(move || {
            sync_catalog::changes_mode(&config, &user, &scope, cursor, limit, &prefix, bootstrap)
        })
        .await
    };
    match result {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn sync_rename_handler(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match sync_api_user(&state.config, &headers, true, "/api/v2/sync/rename") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input = (|| -> Result<_> {
        let (version, scope) = sync_dto_scope(&body, 4)?;
        let expected = sync_revision(&body, version, 1)?;
        let raw = body.get("file_id").and_then(Value::as_str).context("invalid-sync-request")?;
        let id = sync_catalog::decode_file_id(&state.config, &user, &scope, raw, version, true)?;
        let path = body
            .get("new_path")
            .and_then(Value::as_str)
            .filter(|v| v.len() <= 4096)
            .context("invalid-sync-request")?
            .to_owned();
        Ok((version, scope, expected, id, path))
    })();
    let (version, scope, expected, id, path) = match input {
        Ok(value) => value,
        Err(error) => return api_error(error),
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || {
        let value = sync_catalog::rename_in(&config, &user, &scope, &id, expected, &path)?;
        Ok::<Value, anyhow::Error>(sync_catalog::response_object(&user, &scope, version, value))
    })
    .await
    {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn sync_delete_handler(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match sync_api_user(&state.config, &headers, true, "/api/v2/sync/delete") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let input = (|| -> Result<_> {
        let (version, scope) = sync_dto_scope(&body, 3)?;
        let expected = sync_revision(&body, version, 1)?;
        let raw = body.get("file_id").and_then(Value::as_str).context("invalid-sync-request")?;
        let id = sync_catalog::decode_file_id(&state.config, &user, &scope, raw, version, true)?;
        Ok((version, scope, expected, id))
    })();
    let (version, scope, expected, id) = match input {
        Ok(value) => value,
        Err(error) => return api_error(error),
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || {
        let value = sync_catalog::delete_in(&config, &user, &scope, &id, expected)?;
        Ok::<Value, anyhow::Error>(sync_catalog::response_object(&user, &scope, version, value))
    })
    .await
    {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn sync_download_handler(
    State(state): State<AppState>,
    AxumPath(file_id): AxumPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    method: Method,
) -> Response {
    let user = match sync_api_user(&state.config, &headers, false, "/api/v2/sync/download") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let scope = query.get("scope").cloned().unwrap_or_else(|| "home".into());
    let version = match query.get("v").map(String::as_str) {
        None | Some("1") => 1,
        Some("2") => 2,
        _ => return api_error(anyhow::anyhow!("invalid-sync-request")),
    };
    let expected = match query
        .get("expected_revision")
        .and_then(|raw| if version == 1 { raw.parse::<i64>().ok() } else { sync_decimal(raw) })
        .filter(|v| *v >= 1)
    {
        Some(v) => v,
        None => return api_error(anyhow::anyhow!("invalid-sync-request")),
    };
    let file_id = match sync_catalog::decode_file_id(&state.config, &user, &scope, &file_id, version, false) {
        Ok(value) => value,
        Err(error) => return api_error(error),
    };
    let config = Arc::clone(&state.config);
    let opened = tokio::task::spawn_blocking(move || -> Result<_> {
        let spec = sync_catalog::download_spec_in(&config, &user, &scope, &file_id, expected)?;
        let file =
            fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&spec.path)?;
        let meta = file.metadata()?;
        let mtime_ns = meta.mtime().saturating_mul(1_000_000_000).saturating_add(meta.mtime_nsec());
        let ctime_ns = meta.ctime().saturating_mul(1_000_000_000).saturating_add(meta.ctime_nsec());
        if !meta.is_file()
            || meta.len() != spec.size
            || meta.dev() != spec.device
            || meta.ino() != spec.inode
            || mtime_ns != spec.mtime_ns
            || ctime_ns != spec.ctime_ns
        {
            bail!("sync-revision-conflict")
        }
        sync_catalog::require_scope(&config, &user, &scope, false)?;
        Ok((file, spec))
    })
    .await;
    let (file, spec) = match opened {
        Ok(Ok(value)) => value,
        Ok(Err(error)) => return api_error(error),
        Err(_) => return auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    };
    let response = crate::http_file::serve_opened(
        file,
        &spec.name,
        &headers,
        &method,
        Some(mime_guess::from_path(&spec.name).first_raw().unwrap_or("application/octet-stream")),
        Some(&spec.etag),
        None,
    )
    .await;
    attachment(response, &spec.name)
}

async fn sync_tokens_list(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/sync/tokens") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match sync_tokens::list(&state.config, &user) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}
async fn sync_tokens_create(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/sync/tokens") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match sync_tokens::create(&state.config, &user, &body) {
        Ok(value) => auth::v2_json(StatusCode::CREATED, value),
        Err(error) => api_error(error),
    }
}
async fn sync_tokens_revoke(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/sync/tokens/item") {
        Ok(v) => v,
        Err(r) => return r,
    };
    match sync_tokens::revoke(&state.config, &user, &id) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}
async fn sync_enrollment_start(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<sync_enrollment::StartRequest>,
) -> Response {
    if lifecycle::require_writable(&state.config).is_err() {
        return auth::v2_error("emergency-read-only", StatusCode::SERVICE_UNAVAILABLE);
    }
    let ip = auth::remote_ip(peer, &headers, &state.config);
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || sync_enrollment::start(&config, ip, body)).await {
        Ok(Ok(value)) => auth::v2_json(StatusCode::CREATED, value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn sync_enrollment_poll(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<sync_enrollment::PollRequest>,
) -> Response {
    let ip = auth::remote_ip(peer, &headers, &state.config);
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || sync_enrollment::poll(&config, ip, body)).await {
        Ok(Ok((status, value))) => {
            auth::v2_json(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), value)
        }
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn sync_enrollment_ack(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<sync_enrollment::PollRequest>,
) -> Response {
    let ip = auth::remote_ip(peer, &headers, &state.config);
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || sync_enrollment::acknowledge(&config, ip, body)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn sync_enrollment_status(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, false, true, "/api/v2/sync/enroll/status") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let Some(code) = query.get("code").filter(|value| value.len() <= 32).cloned() else {
        return auth::v2_error("invalid-sync-enrollment-request", StatusCode::BAD_REQUEST);
    };
    let key = format!("{}\0{}", user.id, auth::remote_ip(peer, &headers, &state.config));
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || sync_enrollment::browser_status(&config, &user, key, &code)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn sync_enrollment_approve(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<sync_enrollment::CodeRequest>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/sync/enroll/approve") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let key = format!("{}\0{}", user.id, auth::remote_ip(peer, &headers, &state.config));
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || sync_enrollment::approve(&config, &user, key, body)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn sync_enrollment_deny(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<sync_enrollment::CodeRequest>,
) -> Response {
    let user = match auth::authenticate(&state.config, &headers, true, true, "/api/v2/sync/enroll/deny") {
        Ok(value) => value,
        Err(response) => return response,
    };
    let key = format!("{}\0{}", user.id, auth::remote_ip(peer, &headers, &state.config));
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || sync_enrollment::deny(&config, &user, key, body)).await {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(error)) => api_error(error),
        Err(_) => auth::v2_error("internal-error", StatusCode::INTERNAL_SERVER_ERROR),
    }
}
async fn sync_token_self_revoke(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match sync_api_user(&state.config, &headers, true, "/api/v2/sync/token/self") {
        Ok(value) => value,
        Err(response) => return response,
    };
    match sync_tokens::revoke_self(&state.config, &user) {
        Ok(value) => auth::v2_ok(value),
        Err(error) => api_error(error),
    }
}

#[path = "namespace_move_http.rs"]
mod namespace_move_http;

fn native_storage_error(error: anyhow::Error) -> Response {
    let raw = error.to_string();
    let code = raw.split(':').next().unwrap_or("");
    let status = match code {
        "step-up-required"
        | "step-up-session-invalid"
        | "storage-admin-required"
        | "storage-operation-not-allowed"
        | "storage-quota-exceeds-policy"
        | "forbidden" => StatusCode::FORBIDDEN,
        "storage-job-not-found" | "storage-snapshot-not-found" | "storage-stream-not-found" => StatusCode::NOT_FOUND,
        "storage-prepared-target-changed"
        | "storage-prepared-request-expired-or-invalid"
        | "storage-receive-not-resumable" => StatusCode::CONFLICT,
        "storage-request-invalid"
        | "storage-request-options-invalid"
        | "storage-prepared-request-invalid"
        | "storage-namespace-invalid"
        | "storage-id-invalid" => StatusCode::BAD_REQUEST,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    let public = if (code.starts_with("storage-") || code.starts_with("step-up-"))
        && code.len() <= 80
        && code.bytes().all(|v| v.is_ascii_lowercase() || v == b'-')
    {
        code
    } else {
        "storage-native-unavailable"
    };
    auth::v2_error(public, status)
}
async fn native_storage_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match require_admin(&state.config, &headers, false, "/api/v2/admin/storage/native") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let scope = query.get("scope").cloned().unwrap_or_else(|| "home".into());
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || crate::storage_backend::native::status(&config, &user, &scope)).await {
        Ok(Ok(v)) => auth::v2_ok(v),
        Ok(Err(e)) => native_storage_error(e),
        Err(_) => native_storage_error(anyhow::anyhow!("storage-native-unavailable")),
    }
}
async fn native_storage_prepare(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/storage/native/prepare") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || crate::storage_backend::native::prepare(&config, &user, &body)).await {
        Ok(Ok(v)) => auth::v2_ok(v),
        Ok(Err(e)) => native_storage_error(e),
        Err(_) => native_storage_error(anyhow::anyhow!("storage-native-unavailable")),
    }
}
async fn native_storage_enqueue(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match require_admin(&state.config, &headers, true, "/api/v2/admin/storage/native/jobs") {
        Ok(v) => v,
        Err(r) => return r,
    };
    if body.as_object().is_none_or(|o| o.len() != 3 || !o.contains_key("prepared") || !o.contains_key("step_up_token"))
        || body.get("v").and_then(Value::as_i64) != Some(1)
    {
        return native_storage_error(anyhow::anyhow!("storage-request-invalid"));
    }
    let token = crate::security_stepup::supplied_token(&headers, &body).to_owned();
    let prepared = body["prepared"].clone();
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || {
        crate::storage_backend::native::enqueue(&config, &user, &prepared, &token)
    })
    .await
    {
        Ok(Ok(v)) => auth::v2_json(StatusCode::ACCEPTED, v),
        Ok(Err(e)) => native_storage_error(e),
        Err(_) => native_storage_error(anyhow::anyhow!("storage-native-unavailable")),
    }
}
async fn native_storage_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let user = match require_admin(&state.config, &headers, false, "/api/v2/admin/storage/native/jobs/item") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || crate::storage_backend::native::job_status(&config, &user, &id)).await {
        Ok(Ok(v)) => auth::v2_ok(v),
        Ok(Err(e)) => native_storage_error(e),
        Err(_) => native_storage_error(anyhow::anyhow!("storage-native-unavailable")),
    }
}
async fn native_storage_snapshots(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match require_admin(&state.config, &headers, false, "/api/v2/admin/storage/native/snapshots") {
        Ok(v) => v,
        Err(r) => return r,
    };
    let scope = query.get("scope").cloned();
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || {
        crate::storage_backend::native::list_snapshots(&config, &user, scope.as_deref())
    })
    .await
    {
        Ok(Ok(v)) => auth::v2_ok(json!({"v":1,"items":v})),
        Ok(Err(e)) => native_storage_error(e),
        Err(_) => native_storage_error(anyhow::anyhow!("storage-native-unavailable")),
    }
}

pub async fn run() -> Result<()> {
    let config = Arc::new(Config::load()?);
    let existing_db = config.db.exists();
    let mut recovery =
        if existing_db { lifecycle::boot_check(&config)? } else { json!({"v":1,"read_only":false,"bootstrap":true}) };
    if recovery["read_only"].as_bool() != Some(true) {
        db::initialize(&config)?;
        // A brand-new appliance requires admins to enrol TOTP or a passkey before
        // admin APIs open. Upgraded appliances keep their current policy.
        if !existing_db {
            db::open(&config.db)?
                .execute("INSERT OR IGNORE INTO settings(name,value) VALUES('admin_mfa_required','1')", [])?;
        }
        // Sidecars wired by environment on an earlier build become visible installs,
        // so the app store reflects what is actually running on this appliance.
        match crate::apps::adopt_environment(&config) {
            Ok(n) if n > 0 => eprintln!("apps: adopted {n} environment-configured sidecar(s)"),
            Err(failure) => eprintln!("apps: adoption skipped: {failure}"),
            _ => {}
        }
        // Before the SMB server starts: Docker would create a missing one for it, owned by root.
        for folder in ["shared", "homes", "teams"] {
            fs::create_dir_all(config.root.join(folder))?;
        }
        let snapshot_reconcile = snapshots::reconcile(&config)?;
        let restore_reconcile = snapshots::reconcile_restore_journals(&config)?;
        if snapshot_reconcile["recovered"].as_array().is_some_and(|items| !items.is_empty())
            || snapshot_reconcile["failed"].as_array().is_some_and(|items| !items.is_empty())
            || snapshot_reconcile["missing"].as_array().is_some_and(|items| !items.is_empty())
            || restore_reconcile["recovered"].as_array().is_some_and(|items| !items.is_empty())
            || restore_reconcile["failed"].as_array().is_some_and(|items| !items.is_empty())
        {
            eprintln!("snapshot reconciliation: catalog={snapshot_reconcile} restore={restore_reconcile}");
        }
        shares::reconcile_transfers(&config)?;
        mutations::reconcile_mutation_journal(&config)?;
        mutations::reconcile_trash_journal(&config)?;
        uploads::reconcile_upload_sessions_on_startup(&config)?;
        recovery = lifecycle::boot_check(&config)?;
    }
    if recovery["read_only"].as_bool() == Some(true) {
        eprintln!("recovery gate active: {recovery}");
    }
    let unfinished = (recovery["read_only"].as_bool() != Some(true)).then(|| config.root.clone());
    let addr = (config.host, config.port);
    spawn_maintenance_reconciler(Arc::clone(&config));
    crate::google_calendar::spawn_sync_loop(Arc::clone(&config));
    let state = AppState { config };
    let app = Router::new()
        .route("/dav/", any(webdav_proxy))
        .route("/dav/{*path}", any(webdav_proxy))
        .route("/.well-known/caldav", any(pim_well_known_caldav))
        .route("/.well-known/carddav", any(pim_well_known_carddav))
        .route("/caldav/", any(pim_dav))
        .route("/caldav/{*path}", any(pim_dav))
        .route("/carddav/", any(pim_dav))
        .route("/carddav/{*path}", any(pim_dav))
        .route("/pim/principals/", any(pim_dav))
        .route("/pim/principals/{*path}", any(pim_dav))
        .route("/api/health", get(health))
        .route(
            "/api/v2/app-center/{*path}",
            any(|State(state): State<AppState>, request: Request<Body>| {
                crate::app_center_proxy::handle(state.config.root.clone(), request)
            }),
        )
        .route("/api/v2/admin/readiness", get(admin_readiness))
        .route("/api/v2/admin/recovery-evidence", get(admin_recovery_evidence))
        .route("/api/v2/admin/system-update", get(system_update_view).post(system_update_request))
        .route("/api/v2/admin/components", get(components_view).post(components_request))
        .route("/api/v2/login", post(login))
        .route("/api/login", post(login))
        .route("/api/v2/guest", post(guest_login_handler))
        .route("/api/v2/oidc/config", get(oidc_config_handler))
        .route("/api/v2/oidc/start", get(oidc_start_handler))
        .route("/api/v2/oidc/callback", get(oidc_callback_handler))
        .route("/api/v2/oidc/link/start", post(oidc_link_start_handler))
        .route("/api/v2/oidc/status", get(oidc_status_handler))
        .route("/api/v2/admin/oidc", get(oidc_admin_overview_handler))
        .route("/api/v2/admin/oidc/links", post(oidc_admin_link_handler))
        .route("/api/v2/admin/oidc/links/{user_id}", delete(oidc_admin_unlink_handler))
        .route("/api/v2/ldap/config", get(ldap_config_handler))
        .route("/api/v2/ldap/login", post(ldap_login_handler))
        .route("/api/v2/ldap/link", post(ldap_link_handler))
        .route("/api/v2/ldap/status", get(ldap_status_handler))
        .route("/api/v2/admin/ldap", get(ldap_admin_overview_handler))
        .route("/api/v2/admin/ldap/links", post(ldap_admin_link_handler))
        .route("/api/v2/admin/ldap/links/{user_id}", delete(ldap_admin_unlink_handler))
        // OCM federation. Discovery and the two inbound endpoints are reachable
        // without a session by protocol design; peer allowlisting is enforced in
        // the handlers. The /api/v2 surfaces require a session as usual.
        .route("/.well-known/ocm", get(ocm_discovery))
        .route("/ocm-provider", get(ocm_discovery))
        .route("/ocm/shares", post(ocm_receive_share))
        .route("/ocm/invite-accepted", post(ocm_invite_accepted))
        .route("/api/v2/admin/federation/peers", get(federation_peers_get).post(federation_peers_post))
        .route("/api/v2/admin/federation/peers/{domain}", delete(federation_peer_delete))
        .route("/api/v2/federation/shares", get(federation_outgoing_get).post(federation_outgoing_post))
        .route("/api/v2/federation/shares/{id}", delete(federation_outgoing_delete))
        .route("/api/v2/federation/incoming", get(federation_incoming_get))
        .route("/api/v2/federation/incoming/{id}", post(federation_incoming_post))
        .route("/api/v2/federation/incoming/{id}/list", get(federation_incoming_list))
        .route("/api/v2/federation/incoming/{id}/file", get(federation_incoming_file))
        .route("/api/v2/federation/invites", get(federation_invites_get).post(federation_invites_post))
        .route("/ocm/dav/{provider_id}", any(ocm_dav_root))
        .route("/ocm/dav/{provider_id}/", any(ocm_dav_root))
        .route("/ocm/dav/{provider_id}/{*path}", any(ocm_dav))
        .route("/api/v2/passkeys/config", get(passkey_config))
        .route("/api/v2/passkeys/register/start", post(passkey_register_start))
        .route("/api/v2/passkeys/register/finish", post(passkey_register_finish))
        .route("/api/v2/passkeys/reauth/start", post(passkey_reauth_start))
        .route("/api/v2/passkeys/reauth/finish", post(passkey_reauth_finish))
        .route("/api/v2/passkeys/auth/start", post(passkey_auth_start))
        .route("/api/v2/passkeys/auth/finish", post(passkey_auth_finish))
        .route("/api/v2/me", get(me))
        .route("/api/v2/capabilities", get(capabilities))
        .route("/api/v2/comments", get(comments_list).post(comments_create))
        .route("/api/v2/comments/{id}", axum::routing::patch(comments_update).delete(comments_delete))
        .route("/api/v2/mentions", get(mentions_list))
        .route("/api/v2/mentions/read", post(mentions_read))
        .route("/api/v2/integrations/google-calendar/status", get(google_calendar_status))
        .route("/api/v2/integrations/google-calendar/connect", post(google_calendar_connect))
        .route("/api/v2/integrations/google-calendar/callback", get(google_calendar_callback))
        .route("/api/v2/integrations/google-calendar/disconnect", post(google_calendar_disconnect))
        .route("/api/v2/integrations/google-calendar/sync", post(google_calendar_sync))
        .route("/api/v2/pim/collections", get(pim_collections_get).post(pim_collections_create))
        .route("/api/v2/pim/collections/{id}", delete(pim_collection_delete))
        .route("/api/v2/pim/objects", get(pim_objects_get))
        .route("/api/v2/pim/objects/{id}", delete(pim_object_delete))
        .route("/api/v2/pim/events", post(pim_event_upsert))
        .route("/api/v2/pim/contacts", post(pim_contact_upsert))
        .route("/api/v2/files/list", get(files_list))
        .route("/api/v2/sync/capabilities", get(sync_capabilities_handler))
        .route("/api/v2/sync/changes", get(sync_changes_handler))
        .route("/api/v2/sync/rename", post(sync_rename_handler))
        .route("/api/v2/sync/delete", post(sync_delete_handler))
        .route("/api/v2/sync/download/{file_id}", get(sync_download_handler))
        .route("/api/v2/sync/upload/complete", post(sync_resumable_complete))
        .route("/api/v2/sync/tokens", get(sync_tokens_list).post(sync_tokens_create))
        .route("/api/v2/sync/tokens/{id}", delete(sync_tokens_revoke))
        .route("/api/v2/sync/enroll/start", post(sync_enrollment_start))
        .route("/api/v2/sync/enroll/poll", post(sync_enrollment_poll))
        .route("/api/v2/sync/enroll/ack", post(sync_enrollment_ack))
        .route("/api/v2/sync/enroll/status", get(sync_enrollment_status))
        .route("/api/v2/sync/enroll/approve", post(sync_enrollment_approve))
        .route("/api/v2/sync/enroll/deny", post(sync_enrollment_deny))
        .route("/api/v2/sync/token/self", delete(sync_token_self_revoke))
        .route("/api/v2/files/download", get(download))
        .route("/api/v2/files/download-ticket", post(download_ticket_create))
        .route("/d/{token}", get(download_ticket_get))
        .route("/api/v2/files/preview", get(preview))
        .route("/api/v2/files/upload", put(direct_upload_handler))
        .route(
            "/api/v2/files/{action}",
            get(file_action_get).post(file_mutation).delete(delete_file).patch(file_metadata_patch),
        )
        .route("/api/v2/uploads/resumable", get(resumable_lookup).post(resumable_create))
        .route("/api/v2/uploads/conflicts", post(upload_conflicts))
        .route("/api/v2/uploads/conflicts/resolve", post(upload_conflicts_resolve))
        .route("/api/v2/uploads/resumable/complete", post(resumable_complete))
        .route("/api/v2/uploads/resumable/{id}", get(resumable_status).put(resumable_put).delete(resumable_cancel))
        .route("/api/v2/storage", get(storage))
        .route("/api/v2/info", get(info))
        .route("/api/v2/version", get(info))
        .route("/api/v2/upload-token", post(upload_token))
        .route("/api/v2/logout", post(logout))
        .route("/api/v2/files/guest-edit", post(guest_edit))
        .route("/api/v2/files/office-session", post(office_session))
        .route("/api/v2/files/office-content", get(office_content))
        .route("/api/v2/files/office-source", get(office_source))
        .route("/api/v2/files/office-callback", post(office_callback))
        .route("/api/v2/files/office-place", get(office_place))
        .route("/api/v2/files/office-save-as", post(office_save_as))
        .route("/api/v2/files/office-convert-save", post(office_convert_save))
        .route("/api/v2/files/hwp-session", post(hwp_session))
        .route("/api/v2/files/hwp-content", get(hwp_content))
        .route("/api/v2/files/hwp-save", post(hwp_save))
        .route("/api/v2/files/hwp-save-as", post(hwp_save_as))
        .route("/api/v2/files/text-session", post(text_session))
        .route("/api/v2/files/text-content", get(text_content))
        .route("/api/v2/files/text-save", post(text_save))
        .route("/api/v2/files/text-save-as", post(text_save_as))
        .route("/api/v2/files/thumbnail", get(file_thumbnail))
        .route("/api/v2/files/video-info", get(file_video_info))
        .route("/api/v2/files/subtitles", get(file_subtitles))
        .route("/api/v2/files/document", get(file_document))
        .route("/api/v2/files/archive-list", get(file_archive_list))
        .route("/api/v2/files/archive-member", get(file_archive_member))
        .route("/api/v2/files/pdf-tool", post(file_pdf_tool))
        .route("/api/v2/files/archive", post(file_archive_create))
        .route("/api/v2/files/archive-jobs", post(crate::archive_jobs::create).get(crate::archive_jobs::lookup))
        .route("/api/v2/files/archive-jobs/{id}", get(crate::archive_jobs::status).delete(crate::archive_jobs::status))
        .route("/api/v2/files/extract", post(crate::unpack::start))
        .route("/api/v2/files/extract/{id}", get(crate::unpack::status).delete(crate::unpack::status))
        .route("/api/v2/media/gallery", get(media_gallery))
        .route("/api/v2/media/months", get(media_months))
        .route("/api/v2/media/places", get(media_places))
        .route("/api/v2/media/map", get(media_map))
        .route("/api/v2/albums", get(albums).post(albums))
        .route("/api/v2/albums/{id}", axum::routing::patch(albums).delete(albums))
        .route("/api/v2/media/index", post(media_index))
        .route("/api/v2/media/derivatives", post(media_derivative_create))
        .route("/api/v2/media/assets/{id}", get(media_asset))
        .route("/api/v2/media/derivatives/{id}/artifact", get(media_derivative_artifact))
        .route("/api/v2/media/derivatives/{id}", get(media_derivative_status))
        .route("/api/v2/snapshots", get(snapshots_list).post(snapshot_create))
        .route("/api/v2/snapshots/restore", post(snapshot_restore))
        .route("/api/v2/snapshots/verify", post(snapshot_verify))
        .route("/api/v2/snapshots/restore-path", post(snapshot_restore_path))
        .route("/api/v2/snapshots/schedule", post(snapshot_schedule))
        .route("/api/v2/snapshots/lock", post(snapshot_lock))
        .route("/api/v2/snapshots/schedule/{id}", delete(snapshot_schedule_delete))
        .route("/api/v2/snapshots/{id}", delete(snapshot_delete))
        .route("/api/v2/admin/backups", get(backups_list).post(backup_create))
        .route("/api/v2/admin/backups/toggle", post(backup_toggle))
        .route("/api/v2/admin/backups/run", post(backup_run))
        .route("/api/v2/admin/backups/restore", post(backup_restore))
        .route("/api/v2/admin/backups/drill", post(backup_drill))
        .route("/api/v2/admin/backups/{id}", delete(backup_delete))
        .route("/api/v2/admin/backup-targets", get(backup_targets_list))
        .route("/api/v2/admin/backup-targets/probe", post(backup_target_probe))
        .route("/api/v2/admin/recovery-kit", post(recovery_kit_make))
        .route("/api/v2/admin/backup-connections", post(backup_connection_save))
        .route("/api/v2/admin/backup-connections/scan", post(backup_connection_scan))
        .route("/api/v2/admin/backup-connections/google/start", post(backup_connection_google_start))
        .route("/api/v2/admin/backup-connections/google/finish", post(backup_connection_google_finish))
        .route("/api/v2/admin/backup-connections/{name}", delete(backup_connection_delete))
        .route("/api/v2/vault", get(vault_list).post(vault_create))
        .route("/api/v2/vault/{id}/rename", post(vault_rename))
        .route("/api/v2/vault/{id}", delete(vault_delete_folder))
        .route("/api/v2/vault/items", post(vault_item_create))
        .route("/api/v2/vault/items/{id}/upload-status", get(vault_item_status))
        .route("/api/v2/vault/items/{id}/complete", post(vault_item_complete))
        .route("/api/v2/vault/items/{id}/metadata", axum::routing::patch(vault_item_metadata))
        .route("/api/v2/vault/items/metadata-batch", post(vault_items_metadata_batch))
        .route("/api/v2/vault/items/{id}/move", post(vault_item_move))
        .route("/api/v2/vault/items/{id}/thumbnail", get(vault_thumb_get).put(vault_thumb_put))
        .route("/api/v2/vault/items/{id}/thumbnail/claim", post(vault_thumb_claim))
        .route("/api/v2/vault/items/{id}", get(vault_item_get).put(vault_item_put).delete(vault_item_delete))
        .route("/api/v2/shares", get(shares_list).post(shares_create))
        .route("/api/v2/shares/{id}", delete(share_revoke))
        .route("/s/{id}", get(public_share))
        .route("/s/{id}/unlock", post(public_share_unlock))
        .route("/r/{id}", get(public_request_page).put(public_request_upload))
        .route("/api/v2/trash", get(trash_list).delete(trash_purge_all))
        .route("/api/v2/trash/restore", post(trash_restore))
        .route("/api/v2/trash/{id}", delete(trash_purge_one))
        .route("/api/v2/versions", get(versions_list))
        .route("/api/v2/versions/capture", post(version_capture))
        .route("/api/v2/versions/restore", post(version_restore))
        .route("/api/v2/admin/storage/native", get(native_storage_status))
        .route("/api/v2/admin/storage/native/prepare", post(native_storage_prepare))
        .route("/api/v2/admin/storage/native/jobs", post(native_storage_enqueue))
        .route("/api/v2/admin/storage/native/jobs/{id}", get(native_storage_job))
        .route("/api/v2/admin/storage/native/snapshots", get(native_storage_snapshots))
        .merge(namespace_move_http::routes())
        .route("/api/v2/{*rest}", get(control_get).post(control_post).delete(control_delete))
        .route("/office", get(office_page))
        .route("/office.html", get(office_page))
        .route("/text", get(text_page))
        .route("/text.html", get(text_page))
        .route("/hwp", get(hwp_page))
        .route("/hwp.html", get(hwp_page))
        .route("/hwp-preview", get(hwp_preview_page))
        .route("/hwp-preview.html", get(hwp_preview_page))
        .route("/.well-known/assetlinks.json", get(assetlinks))
        .route("/assets/{*path}", get(static_asset))
        .route("/", get(root))
        .layer(middleware::from_fn(performance_observer))
        .layer(middleware::from_fn_with_state(state.clone(), recovery_write_gate))
        .layer(json_compression())
        .with_state(state);
    // Small responses (JSON, thumbnails, short files) otherwise wait on Nagle
    // plus the peer's delayed ACK, which measured a flat 44 ms per keep-alive
    // request on Linux.
    let listener = axum::serve::ListenerExt::tap_io(tokio::net::TcpListener::bind(addr).await?, |tcp| {
        let _ = tcp.set_nodelay(true);
    });
    // The port is ours, so no other server is unpacking, and this one has not begun.
    if let Some(data) = unfinished {
        crate::unpack::clear_unfinished(&data)
    }
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_v2_revisions_are_canonical_strings_and_v1_numbers_remain_compatible() {
        for (raw, expected) in [("0", 0), ("1", 1), ("9223372036854775807", i64::MAX)] {
            assert_eq!(sync_revision(&json!({"expected_revision":raw}), 2, 0).unwrap(), expected);
            assert_eq!(sync_decimal(raw), Some(expected));
        }
        for raw in ["", "00", "01", "+1", "-0", "-1", " 1", "1 ", "1.0", "1e0", "9223372036854775808"] {
            assert!(sync_revision(&json!({"expected_revision":raw}), 2, 0).is_err(), "{raw}");
            assert_eq!(sync_decimal(raw), None, "{raw}");
        }
        assert!(sync_revision(&json!({"expected_revision":1}), 2, 0).is_err());
        assert!(sync_revision(&json!({"expected_revision":"0"}), 2, 1).is_err());
        assert_eq!(sync_revision(&json!({"expected_revision":1}), 1, 1).unwrap(), 1);
        assert_eq!(sync_revision(&json!({"expected_revision":0}), 1, 0).unwrap(), 0);
        assert!(sync_revision(&json!({"expected_revision":"1"}), 1, 1).is_err());
        assert!(sync_revision(&json!({"expected_revision":-1}), 1, 0).is_err());
        assert!(sync_revision(&json!({"expected_revision":"1"}), 3, 0).is_err());
    }

    #[tokio::test]
    async fn sync_replacement_errors_preserve_retry_status_without_exposing_internal_journals() {
        for (code, expected, public) in [
            ("sync-replacement-busy", StatusCode::CONFLICT, "sync-replacement-busy"),
            ("sync-replacement-pending", StatusCode::CONFLICT, "sync-replacement-pending"),
            (
                "sync-replacement-filesystem-unsupported",
                StatusCode::CONFLICT,
                "sync-replacement-filesystem-unsupported",
            ),
            ("sync-replacement-lease-lost", StatusCode::CONFLICT, "sync-replacement-lease-lost"),
            ("sync-replacement-incoming-changed", StatusCode::CONFLICT, "sync-replacement-incoming-changed"),
            ("sync-replacement-recovery-failed", StatusCode::SERVICE_UNAVAILABLE, "sync-replacement-recovery-failed"),
            ("sync-replacement-not-preserved", StatusCode::SERVICE_UNAVAILABLE, "sync-replacement-not-preserved"),
            ("sync-replacement-invalid-journal", StatusCode::INTERNAL_SERVER_ERROR, "internal-error"),
        ] {
            let response = api_error(anyhow::anyhow!(code));
            assert_eq!(response.status(), expected);
            let bytes = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["error"]["code"], public);
        }
    }

    #[test]
    fn guest_password_header_and_errors_keep_required_distinct_from_invalid() {
        let empty = HeaderMap::new();
        assert_eq!(guest_file_password_header(&empty).unwrap(), None);
        assert_eq!(api_error(anyhow::anyhow!("guest-file-password-required")).status(), StatusCode::FORBIDDEN);

        let mut valid = HeaderMap::new();
        valid.insert("x-shnas-guest-file-password", HeaderValue::from_static("3141"));
        assert_eq!(guest_file_password_header(&valid).unwrap(), Some("3141"));
        assert_eq!(api_error(anyhow::anyhow!("guest-file-password-invalid")).status(), StatusCode::FORBIDDEN);

        let mut malformed = HeaderMap::new();
        malformed.insert("x-shnas-guest-file-password", HeaderValue::from_bytes(&[0xff]).unwrap());
        assert_eq!(guest_file_password_header(&malformed).unwrap_err().to_string(), "guest-file-password-invalid");
    }
}

#[cfg(test)]
mod static_performance_tests {
    use super::*;
    use std::io::Write;
    fn fixture() -> (tempfile::TempDir, AppState) {
        let tmp = tempfile::tempdir().unwrap();
        let mut config = Config::test(tmp.path());
        config.static_root = tmp.path().join("web");
        fs::create_dir(&config.static_root).unwrap();
        let state = AppState { config: Arc::new(config) };
        (tmp, state)
    }
    #[tokio::test]
    async fn public_asset_gzip_negotiates_and_preserves_bytes_and_security() {
        let (_tmp, state) = fixture();
        let plain = b"const message='public static fixture';".repeat(500);
        fs::write(state.config.static_root.join("app.js"), &plain).unwrap();
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        encoder.write_all(&plain).unwrap();
        fs::write(state.config.static_root.join("app.js.gz"), encoder.finish().unwrap()).unwrap();
        for accepted in ["gzip", "gzip;q=0"] {
            let mut headers = HeaderMap::new();
            headers.insert("accept-encoding", HeaderValue::from_str(accepted).unwrap());
            let response = static_asset(
                State(state.clone()),
                AxumPath("app.js".into()),
                Query(HashMap::from([("v".into(), "fixture".into())])),
                headers,
                Method::GET,
            )
            .await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()["vary"], "Accept-Encoding");
            assert_eq!(response.headers()["x-content-type-options"], "nosniff");
            let compressed = response.headers().get("content-encoding").is_some();
            let raw = axum::body::to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
            if accepted == "gzip" {
                assert!(compressed);
                let mut decoder = flate2::read::GzDecoder::new(raw.as_ref());
                let mut decoded = Vec::new();
                std::io::Read::read_to_end(&mut decoder, &mut decoded).unwrap();
                assert_eq!(decoded, plain);
            } else {
                assert!(!compressed);
                assert_eq!(raw.as_ref(), plain.as_slice());
            }
        }
    }
    #[tokio::test]
    async fn static_head_worker_revalidation_and_escape_guards() {
        let (tmp, state) = fixture();
        fs::write(state.config.static_root.join("sw.js"), b"self.addEventListener('fetch',()=>{});").unwrap();
        let response = static_asset(
            State(state.clone()),
            AxumPath("sw.js".into()),
            Query(HashMap::new()),
            HeaderMap::new(),
            Method::HEAD,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["cache-control"], "no-cache");
        assert_eq!(response.headers()["service-worker-allowed"], "/");
        let modified = response.headers()["last-modified"].clone();
        assert!(axum::body::to_bytes(response.into_body(), 1024).await.unwrap().is_empty());
        let mut headers = HeaderMap::new();
        headers.insert("if-modified-since", modified);
        let response =
            static_asset(State(state.clone()), AxumPath("sw.js".into()), Query(HashMap::new()), headers, Method::GET)
                .await;
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
        fs::write(tmp.path().join("outside"), b"not public").unwrap();
        std::os::unix::fs::symlink(tmp.path().join("outside"), state.config.static_root.join("escape.js")).unwrap();
        for path in ["../outside", "/etc/passwd", ".env", "escape.js"] {
            let response = static_asset(
                State(state.clone()),
                AxumPath(path.into()),
                Query(HashMap::new()),
                HeaderMap::new(),
                Method::GET,
            )
            .await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }
}

#[cfg(test)]
mod public_ticket_tests {
    use super::*;
    fn token(config: &Config, claims: &DownloadTicketClaims) -> String {
        let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap());
        let mut signed = b"shnas/download-ticket/v2\0".to_vec();
        signed.extend_from_slice(encoded.as_bytes());
        format!(
            "d2.{encoded}.{}",
            URL_SAFE_NO_PAD.encode(security::hmac_sha256(config.secret.as_ref().as_slice(), &signed))
        )
    }
    #[tokio::test]
    async fn bearer_download_is_scanned_version_bound_and_revoked_with_principal_epoch() {
        let directory = tempfile::tempdir().unwrap();
        let config = Config::test(directory.path());
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        conn.execute("INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES('ticket-user','ticket-user','user','x',0,'active',1)",[]).unwrap();
        drop(conn);
        fs::create_dir_all(config.root.join("homes/ticket-user")).unwrap();
        fs::write(config.root.join("homes/ticket-user/file.txt"), b"ticketbytes").unwrap();
        crate::apps::install_for_test(&config, "clamav", &crate::antivirus::fake_clamd("stream: OK\0")).unwrap();
        crate::antivirus::scan_one(&config, "home:ticket-user", "file.txt").await.unwrap();
        let artifact = crate::public_files::open(&config, "home:ticket-user", "file.txt").unwrap();
        let claims = DownloadTicketClaims {
            v: 2,
            owner: "ticket-user".into(),
            epoch: 0,
            scope: "home".into(),
            path: "file.txt".into(),
            name: "file.txt".into(),
            digest: artifact.digest,
            size: artifact.size,
            exp: auth::now() + 120,
        };
        let value = token(&config, &claims);
        let state = AppState { config: Arc::new(config.clone()) };
        let mut headers = HeaderMap::new();
        headers.insert("range", HeaderValue::from_static("bytes=0-5"));
        let response = download_ticket_get(State(state.clone()), AxumPath(value.clone()), headers, Method::GET).await;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert!(!response.headers().contains_key("x-accel-redirect"));
        assert_eq!(&axum::body::to_bytes(response.into_body(), 100).await.unwrap()[..], b"ticket");
        db::open(&config.db)
            .unwrap()
            .execute("UPDATE users SET session_epoch=session_epoch+1 WHERE id='ticket-user'", [])
            .unwrap();
        assert_eq!(
            download_ticket_get(State(state.clone()), AxumPath(value), HeaderMap::new(), Method::GET).await.status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            download_ticket_get(State(state), AxumPath("d1.old.old".into()), HeaderMap::new(), Method::GET)
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
    }
}

#[cfg(test)]
mod json_compression_tests {
    use super::*;
    use tower::ServiceExt;

    async fn fetch(path: &str, accept: &str) -> Response {
        let big = json!({"items":vec!["shnas-folder-entry";200]});
        let app = Router::new()
            .route(
                "/json",
                get(move || {
                    let big = big.clone();
                    async move { Json(big) }
                }),
            )
            .route("/small", get(|| async { Json(json!({"ok":true})) }))
            .route("/file", get(|| async { ([("content-type", "application/octet-stream")], vec![b'a'; 64 * 1024]) }))
            .layer(json_compression());
        let request =
            axum::http::Request::builder().uri(path).header("accept-encoding", accept).body(Body::empty()).unwrap();
        app.oneshot(request).await.unwrap()
    }

    #[tokio::test]
    async fn large_json_is_compressed_when_accepted() {
        let response = fetch("/json", "br, gzip").await;
        assert_eq!(response.headers().get("content-encoding").unwrap(), "br");
        let response = fetch("/json", "gzip").await;
        assert_eq!(response.headers().get("content-encoding").unwrap(), "gzip");
    }

    #[tokio::test]
    async fn small_json_files_and_plain_clients_stay_identity() {
        assert!(fetch("/small", "gzip").await.headers().get("content-encoding").is_none());
        let file = fetch("/file", "gzip").await;
        assert!(file.headers().get("content-encoding").is_none());
        assert_eq!(file.headers().get("content-length").unwrap(), "65536");
        assert!(fetch("/json", "identity").await.headers().get("content-encoding").is_none());
    }
}
