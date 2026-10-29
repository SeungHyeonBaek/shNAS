//! Namespace relocation uses the same administrator, session and CSRF boundary
//! as native storage. Only the separately privileged host worker touches a pool.
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v2/admin/storage/moves", get(status))
        .route("/api/v2/admin/storage/moves/prepare", post(prepare))
        .route("/api/v2/admin/storage/moves/jobs", post(enqueue))
        .route("/api/v2/admin/storage/moves/jobs/{id}", get(job))
}

fn error(error: anyhow::Error) -> Response {
    let raw = error.to_string();
    let code = raw.split(':').next().unwrap_or("");
    let public = if (code.starts_with("namespace-")
        || code.starts_with("step-up-")
        || code.starts_with("storage-")
        || code == "forbidden")
        && code.len() <= 96
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
    {
        code
    } else {
        "namespace-move-unavailable"
    };
    let status = match public {
        "forbidden" | "namespace-move-admin-required" | "storage-admin-required" => {
            StatusCode::FORBIDDEN
        }
        "namespace-move-job-not-found" | "namespace-move-not-found" => StatusCode::NOT_FOUND,
        "namespace-move-write-barrier" => StatusCode::LOCKED,
        "namespace-move-already-active" => StatusCode::CONFLICT,
        _ if public.starts_with("step-up-") => StatusCode::FORBIDDEN,
        _ if public.ends_with("-invalid") || public.ends_with("-required") => {
            StatusCode::BAD_REQUEST
        }
        _ if public.ends_with("-changed")
            || public.ends_with("-expired")
            || public.ends_with("-busy")
            || public.ends_with("-conflict") =>
        {
            StatusCode::CONFLICT
        }
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    auth::v2_error(public, status)
}

async fn status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match require_admin(
        &state.config,
        &headers,
        false,
        "/api/v2/admin/storage/moves",
    ) {
        Ok(user) => user,
        Err(response) => return response,
    };
    let scope = query.get("scope").cloned().unwrap_or_else(|| "home".into());
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || crate::namespace_move::status(&config, &user, &scope))
        .await
    {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(failure)) => error(failure),
        Err(_) => error(anyhow::anyhow!("namespace-move-unavailable")),
    }
}

async fn prepare(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match require_admin(
        &state.config,
        &headers,
        true,
        "/api/v2/admin/storage/moves/prepare",
    ) {
        Ok(user) => user,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || crate::namespace_move::prepare(&config, &user, &body))
        .await
    {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(failure)) => error(failure),
        Err(_) => error(anyhow::anyhow!("namespace-move-unavailable")),
    }
}

async fn enqueue(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let user = match require_admin(
        &state.config,
        &headers,
        true,
        "/api/v2/admin/storage/moves/jobs",
    ) {
        Ok(user) => user,
        Err(response) => return response,
    };
    if body.as_object().is_none_or(|object| {
        object.len() != 3
            || !object.contains_key("prepared")
            || !object.contains_key("step_up_token")
    }) || body.get("v").and_then(Value::as_i64) != Some(1)
    {
        return error(anyhow::anyhow!("namespace-move-request-invalid"));
    }
    let token = crate::security_stepup::supplied_token(&headers, &body).to_owned();
    let prepared = body["prepared"].clone();
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || {
        crate::namespace_move::enqueue(&config, &user, &prepared, &token)
    })
    .await
    {
        Ok(Ok(value)) => auth::v2_json(StatusCode::ACCEPTED, value),
        Ok(Err(failure)) => error(failure),
        Err(_) => error(anyhow::anyhow!("namespace-move-unavailable")),
    }
}

async fn job(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let user = match require_admin(
        &state.config,
        &headers,
        false,
        "/api/v2/admin/storage/moves/jobs/item",
    ) {
        Ok(user) => user,
        Err(response) => return response,
    };
    let config = Arc::clone(&state.config);
    match tokio::task::spawn_blocking(move || {
        crate::namespace_move::job_status(&config, &user, &id)
    })
    .await
    {
        Ok(Ok(value)) => auth::v2_ok(value),
        Ok(Err(failure)) => error(failure),
        Err(_) => error(anyhow::anyhow!("namespace-move-unavailable")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use rusqlite::params;
    use tower::ServiceExt;

    async fn request(
        app: Router,
        method: &str,
        path: &str,
        user: Option<&auth::SessionUser>,
        csrf: bool,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json");
        if let Some(user) = user {
            request = request.header("cookie", format!("nas_session={}", user.sid));
            if csrf {
                request = request.header("x-csrf-token", &user.csrf);
            }
        }
        let response = app
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        (status, value)
    }

    #[tokio::test]
    async fn every_move_route_requires_current_admin_and_posts_require_csrf() {
        let (_temp, config, user) = crate::namespace_move::test_api_fixture();
        let app = routes().with_state(AppState {
            config: Arc::new(config.clone()),
        });
        for (method, path) in [
            ("GET", "/api/v2/admin/storage/moves"),
            ("POST", "/api/v2/admin/storage/moves/prepare"),
            ("POST", "/api/v2/admin/storage/moves/jobs"),
            ("GET", "/api/v2/admin/storage/moves/jobs/missing"),
        ] {
            assert_eq!(
                request(app.clone(), method, path, None, false, json!({}))
                    .await
                    .0,
                StatusCode::UNAUTHORIZED
            );
        }
        for path in [
            "/api/v2/admin/storage/moves/prepare",
            "/api/v2/admin/storage/moves/jobs",
        ] {
            assert_eq!(
                request(app.clone(), "POST", path, Some(&user), false, json!({}))
                    .await
                    .0,
                StatusCode::FORBIDDEN
            );
        }
        let conn = db::open(&config.db).unwrap();
        conn.execute("UPDATE users SET role='user' WHERE id=?", params![user.id])
            .unwrap();
        for (method, path) in [
            ("GET", "/api/v2/admin/storage/moves"),
            ("POST", "/api/v2/admin/storage/moves/prepare"),
            ("POST", "/api/v2/admin/storage/moves/jobs"),
            ("GET", "/api/v2/admin/storage/moves/jobs/missing"),
        ] {
            assert_eq!(
                request(app.clone(), method, path, Some(&user), true, json!({}))
                    .await
                    .0,
                StatusCode::FORBIDDEN
            );
        }
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM core_jobs WHERE kind='storage.move'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn reviewed_http_action_is_single_use_and_lost_ack_lookup_rechecks_access() {
        let (_temp, config, user) = crate::namespace_move::test_api_fixture();
        let app = routes().with_state(AppState {
            config: Arc::new(config.clone()),
        });
        let (status, state) = request(
            app.clone(),
            "GET",
            "/api/v2/admin/storage/moves?scope=home",
            Some(&user),
            false,
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(state["namespace"], "home:move-admin");
        let (status, plan) = request(
            app.clone(),
            "POST",
            "/api/v2/admin/storage/moves/prepare",
            Some(&user),
            true,
            json!({"v":1,"scope":"home","operation":"copy","target_id":"next"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let conn = db::open(&config.db).unwrap();
        let binding = crate::security_stepup::binding(
            &conn,
            &user,
            "native-storage",
            plan["target"].as_str().unwrap(),
        )
        .unwrap();
        let proof =
            crate::security_stepup::issue(&conn, &config, &user, &binding, "password").unwrap();
        let body =
            json!({"v":1,"prepared":plan["prepared"],"step_up_token":proof["step_up_token"]});
        let durable_state = || {
            conn.query_row(
                "SELECT (SELECT count(*) FROM core_jobs WHERE kind='storage.move'),
                        (SELECT count(*) FROM namespace_moves),
                        (SELECT count(*) FROM security_stepups WHERE user_id=? AND purpose='native-storage' AND target=? AND consumed=0),
                        (SELECT count(*) FROM security_stepups WHERE user_id=? AND purpose='native-storage' AND target=? AND consumed=1)",
                params![user.id, plan["target"].as_str().unwrap(), user.id, plan["target"].as_str().unwrap()],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?, row.get::<_, i64>(3)?)),
            ).unwrap()
        };
        assert_eq!(durable_state(), (0, 0, 1, 0));
        let mut expanded = body.clone();
        expanded["shell"] = json!("forbidden");
        assert_eq!(
            request(
                app.clone(),
                "POST",
                "/api/v2/admin/storage/moves/jobs",
                Some(&user),
                true,
                expanded
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(durable_state(), (0, 0, 1, 0));
        for change_binding in [false, true] {
            let mut modified = body.clone();
            if change_binding {
                modified["prepared"]["binding"]["max_bytes"] = json!(1);
            } else {
                modified["prepared"]["target_relative"] = json!("homes/someone-else");
            }
            let (status, rejected) = request(
                app.clone(),
                "POST",
                "/api/v2/admin/storage/moves/jobs",
                Some(&user),
                true,
                modified,
            )
            .await;
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(rejected["error"]["code"], "namespace-move-policy-changed");
            assert_eq!(durable_state(), (0, 0, 1, 0), "a rejected review must neither create a move/job nor consume its original approval");
        }
        let (status, queued) = request(
            app.clone(),
            "POST",
            "/api/v2/admin/storage/moves/jobs",
            Some(&user),
            true,
            body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(durable_state(), (1, 1, 0, 1));
        let (status, replay) = request(
            app.clone(),
            "POST",
            "/api/v2/admin/storage/moves/jobs",
            Some(&user),
            true,
            body,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(replay["error"]["code"], "namespace-move-already-active");
        assert_eq!(
            durable_state(),
            (1, 1, 0, 1),
            "a replay must keep the original durable job and approval receipt"
        );
        for id in [
            queued["job_id"].as_str().unwrap(),
            plan["target"].as_str().unwrap(),
        ] {
            let (status, found) = request(
                app.clone(),
                "GET",
                &format!("/api/v2/admin/storage/moves/jobs/{id}"),
                Some(&user),
                false,
                json!({}),
            )
            .await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(found["job_id"], queued["job_id"]);
        }
        conn.execute(
            "UPDATE sessions SET revoked=1 WHERE id=?",
            params![user.sid],
        )
        .unwrap();
        assert_eq!(
            request(
                app,
                "GET",
                &format!(
                    "/api/v2/admin/storage/moves/jobs/{}",
                    plan["target"].as_str().unwrap()
                ),
                Some(&user),
                false,
                json!({})
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM core_jobs WHERE kind='storage.move'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
    }
}
