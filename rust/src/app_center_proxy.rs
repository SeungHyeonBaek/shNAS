//! Hands `/api/v2/app-center/` to the App Center service on the host.
//!
//! The service controls Docker, so it stays outside the containers and opens no port:
//! it listens on a private socket in the data folder that both sides can see. It checks
//! the session, administrator role and CSRF token itself by asking this server back.
use crate::auth;
use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderValue, Method, StatusCode},
    response::Response,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub const SOCKET: &str = ".app-center/control.sock";
const MAX_BODY: usize = 32 * 1024;
const MAX_REPLY: usize = 4 * 1024 * 1024;
const FORWARD: &[&str] =
    &["cookie", "user-agent", "x-nas-client-instance", "origin", "x-csrf-token", "content-type", "accept"];

pub async fn handle(root: PathBuf, request: Request) -> Response {
    match forward(&root.join(SOCKET), request).await {
        Ok(response) => response,
        // The page already explains what a missing App Center means.
        Err(StatusCode::NOT_FOUND) => auth::v2_error("not-found", StatusCode::NOT_FOUND),
        Err(StatusCode::PAYLOAD_TOO_LARGE) => auth::v2_error("invalid-request", StatusCode::PAYLOAD_TOO_LARGE),
        Err(status) => auth::v2_error("service-unavailable", status),
    }
}

async fn forward(socket: &Path, request: Request) -> Result<Response, StatusCode> {
    if !matches!(*request.method(), Method::GET | Method::POST) {
        return Err(StatusCode::METHOD_NOT_ALLOWED);
    }
    if !socket.exists() {
        return Err(StatusCode::NOT_FOUND);
    }
    let (parts, body) = request.into_parts();
    let target = parts.uri.path_and_query().map_or(parts.uri.path(), |value| value.as_str());
    // Bound to one path, so nothing in the request can choose where this connects.
    let client = reqwest::Client::builder()
        .unix_socket(socket)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let mut outgoing = client.request(parts.method.clone(), format!("http://app-center{target}"));
    for name in FORWARD {
        for value in parts.headers.get_all(*name) {
            outgoing = outgoing.header(*name, value.clone())
        }
    }
    if parts.method == Method::POST {
        outgoing = outgoing.body(to_bytes(body, MAX_BODY).await.map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?);
    }
    let reply = outgoing.send().await.map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let status = reply.status();
    let bytes =
        to_bytes(Body::from_stream(reply.bytes_stream()), MAX_REPLY).await.map_err(|_| StatusCode::BAD_GATEWAY)?;
    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = status;
    // The service only ever answers with JSON.
    for (name, value) in [
        ("content-type", "application/json; charset=utf-8"),
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
    ] {
        response.headers_mut().insert(name, HeaderValue::from_static(value));
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::UnixListener,
    };

    fn request(method: &str, body: Vec<u8>) -> Request {
        Request::builder()
            .method(method)
            .uri("/api/v2/app-center/plan?x=1")
            .header("cookie", "sid=a")
            .header("x-csrf-token", "t")
            .header("x-forwarded-for", "1.2.3.4")
            .header("authorization", "Bearer secret")
            .body(Body::from(body))
            .unwrap()
    }

    #[tokio::test]
    async fn missing_or_stopped_service_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(handle(tmp.path().into(), request("GET", vec![])).await.status(), StatusCode::NOT_FOUND);
        std::fs::create_dir(tmp.path().join(".app-center")).unwrap();
        // A socket file left behind by a service that is no longer running.
        drop(UnixListener::bind(tmp.path().join(SOCKET)).unwrap());
        assert_eq!(handle(tmp.path().into(), request("GET", vec![])).await.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(handle(tmp.path().into(), request("DELETE", vec![])).await.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(
            handle(tmp.path().into(), request("POST", vec![b'x'; MAX_BODY + 1])).await.status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }

    #[tokio::test]
    async fn only_session_headers_reach_the_service() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join(".app-center")).unwrap();
        let listener = UnixListener::bind(tmp.path().join(SOCKET)).unwrap();
        let service = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut seen = vec![];
            while !seen.ends_with(b"{\"v\":1}") {
                let mut part = [0; 1024];
                let size = stream.read(&mut part).await.unwrap();
                assert!(size > 0);
                seen.extend_from_slice(&part[..size]);
            }
            stream.write_all(b"HTTP/1.1 202 Accepted\r\nset-cookie: a=b\r\ncontent-type: text/html\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}").await.unwrap();
            String::from_utf8(seen).unwrap().to_ascii_lowercase()
        });
        let response = handle(tmp.path().into(), request("POST", b"{\"v\":1}".to_vec())).await;
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        assert!(response.headers()["content-type"].to_str().unwrap().starts_with("application/json"));
        assert!(!response.headers().contains_key("set-cookie"));
        let seen = service.await.unwrap();
        assert!(seen.starts_with("post /api/v2/app-center/plan?x=1 http/1.1"), "{seen}");
        assert!(seen.contains("cookie: sid=a") && seen.contains("x-csrf-token: t"), "{seen}");
        assert!(!seen.contains("x-forwarded-for") && !seen.contains("authorization"), "{seen}");
    }
}
