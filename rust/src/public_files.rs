//! One fail-closed boundary for guest and bearer-link file bytes.
//!
//! A successful decision owns the immutable scanned descriptor. Callers must
//! retain that descriptor through rendering/streaming; a path-only check followed
//! by reopening or X-Accel-Redirect does not preserve the decision.
use crate::{
    antivirus::{self, CleanArtifact},
    auth,
    config::Config,
};
use anyhow::{Context, Result, bail};
use axum::{
    http::{HeaderMap, HeaderValue, Method, StatusCode},
    response::Response,
};
use rusqlite::{OptionalExtension, params};

/// A link delegates this principal's current file rights. This value is never a
/// login session and cannot create a new authenticated session or pass step-up.
pub fn principal(config: &Config, id: &str, epoch: Option<i64>) -> Result<auth::SessionUser> {
    let conn = crate::db::open_readonly(&config.db)?;
    let user = conn.query_row("SELECT id,username,role,state,quota_bytes,must_change_password,session_epoch,guest,created,COALESCE(password_changed,0) FROM users WHERE id=?", params![id], |r| {
        Ok(auth::SessionUser { id:r.get(0)?,username:r.get(1)?,role:r.get(2)?,state:r.get(3)?,quota_bytes:r.get(4)?,must_change_password:r.get::<_,i64>(5)?!=0,
            session_epoch:r.get(6)?,guest:r.get::<_,i64>(7)?!=0,created:r.get(8)?,password_changed:r.get(9)?,privacy_mode:false,
            csrf:String::new(),sid:String::new(),restricted:true,device_id:String::new(),display_name:String::new(),email:String::new(),timezone:String::new(),locale:String::new() })
    }).optional()?.context("not-found")?;
    if user.state != "active" || user.must_change_password || epoch.is_some_and(|v| v != user.session_epoch) {
        bail!("not-found")
    }
    if user.guest
        && !conn
            .query_row("SELECT value FROM settings WHERE name='guest_access'", [], |r| r.get::<_, String>(0))
            .optional()?
            .is_some_and(|value| value == "1")
    {
        bail!("not-found")
    }
    Ok(user)
}

pub fn open(config: &Config, namespace: &str, path: &str) -> Result<CleanArtifact> {
    match antivirus::open_clean_artifact(config, namespace, path) {
        Ok(artifact) => Ok(artifact),
        Err(error) => {
            if matches!(error.to_string().as_str(), "antivirus-scan-pending" | "antivirus-source-changed") {
                // Repeated GETs must not replace the generation being scanned.
                antivirus::enqueue_if_absent(config, namespace, path, "rescan")?;
            }
            Err(error)
        }
    }
}

pub fn error_response(error: anyhow::Error) -> Response {
    let code = error.to_string();
    let (public, status) = match code.as_str() {
        "antivirus-infected" => ("antivirus-infected", StatusCode::UNPROCESSABLE_ENTITY),
        "antivirus-upload-too-large" => ("antivirus-upload-too-large", StatusCode::UNPROCESSABLE_ENTITY),
        "antivirus-upload-unsupported" => ("antivirus-upload-unsupported", StatusCode::UNPROCESSABLE_ENTITY),
        "antivirus-source-changed" => ("antivirus-source-changed", StatusCode::SERVICE_UNAVAILABLE),
        "antivirus-scan-pending" => ("antivirus-scan-pending", StatusCode::SERVICE_UNAVAILABLE),
        "public-upload-filesystem-unsupported" => {
            ("public-upload-filesystem-unsupported", StatusCode::UNPROCESSABLE_ENTITY)
        }
        "public-upload-destination-changed" => ("public-upload-destination-changed", StatusCode::CONFLICT),
        "public-upload-private-storage-required" => {
            ("public-upload-private-storage-required", StatusCode::SERVICE_UNAVAILABLE)
        }
        _ => ("antivirus-scan-unavailable", StatusCode::SERVICE_UNAVAILABLE),
    };
    let mut response = auth::v2_error(public, status);
    if status == StatusCode::SERVICE_UNAVAILABLE {
        response.headers_mut().insert("retry-after", HeaderValue::from_static("30"));
    }
    response
}

pub async fn open_async(config: &Config, namespace: &str, path: &str) -> Result<CleanArtifact, Response> {
    let config = config.clone();
    let namespace = namespace.to_owned();
    let path = path.to_owned();
    match tokio::task::spawn_blocking(move || open(&config, &namespace, &path)).await {
        Ok(Ok(artifact)) => Ok(artifact),
        Ok(Err(error)) => Err(error_response(error)),
        Err(_) => Err(error_response(anyhow::anyhow!("antivirus-scan-unavailable"))),
    }
}

pub async fn serve(
    artifact: CleanArtifact,
    label: &str,
    headers: &HeaderMap,
    method: &Method,
    content_type: Option<&str>,
) -> Response {
    let etag = format!("\"sha256-{}\"", artifact.digest);
    crate::http_file::serve_opened(
        artifact.file,
        label,
        headers,
        method,
        content_type,
        Some(&etag),
        Some(artifact.modified),
    )
    .await
}
