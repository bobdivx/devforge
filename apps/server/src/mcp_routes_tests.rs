//! Tests défensifs du contrôle d'accès des routes MCP (session, isolation workspace).

use super::router;
use crate::state::AppState;
use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use axum::Router;
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tower::ServiceExt;

async fn test_pool() -> Option<sqlx::PgPool> {
    let url = std::env::var("DEVFORGE_TEST_PG").unwrap_or_else(|_| {
        "postgres://devforge:devforge@127.0.0.1:54329/postgres?sslmode=disable".into()
    });
    let probe = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(&url),
    )
    .await;
    match probe {
        Ok(Ok(p)) => {
            p.close().await;
            Some(devforge_database::ephemeral_pg().await)
        }
        _ => {
            eprintln!("Postgres de test injoignable — tests d'accès MCP ignorés");
            None
        }
    }
}

async fn seed_user(state: &AppState, uuid: &str, email: &str, workspace: &str) {
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO users (uuid, email, name, password_hash, role, created_at, updated_at) VALUES ($1, $2, $3, '', 'user', $4, $4)",
    )
    .bind(uuid)
    .bind(email)
    .bind(uuid)
    .bind(&now)
    .execute(&state.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO teams (uuid, name, slug, show_boarding, plan, created_at, updated_at) VALUES ($1, $2, $3, 0, 'free', $4, $4)",
    )
    .bind(workspace)
    .bind(workspace)
    .bind(workspace)
    .bind(&now)
    .execute(&state.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO team_members (team_uuid, user_uuid, role, created_at) VALUES ($1, $2, 'owner', $3)",
    )
    .bind(workspace)
    .bind(uuid)
    .bind(&now)
    .execute(&state.pool)
    .await
    .unwrap();
}

async fn session_token(state: &AppState, user: &str) -> String {
    crate::auth_routes::create_session(state, user)
        .await
        .expect("session")
}

async fn setup() -> Option<(AppState, String, String, String, String)> {
    let pool = test_pool().await?;
    let mut state = AppState::for_tests(pool).await;
    state.mcp = Arc::new(devforge_mcp::McpFacade::with_http_client());
    crate::mcp_routes::bind_mcp_store(&state).await;
    seed_user(&state, "user-a", "a@example.com", "ws-a").await;
    seed_user(&state, "user-b", "b@example.com", "ws-b").await;
    let token_a = session_token(&state, "user-a").await;
    let token_b = session_token(&state, "user-b").await;
    Some((state, token_a, token_b, "ws-a".into(), "ws-b".into()))
}

fn app(state: AppState) -> Router {
    router().with_state(state)
}

async fn send(
    app: Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Body,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if method != "GET" && method != "DELETE" {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let res = app.oneshot(builder.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), 1024 * 1024).await.unwrap();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

async fn get(app: Router, uri: &str, token: Option<&str>) -> (StatusCode, Value) {
    send(app, "GET", uri, token, Body::empty()).await
}

/// Serveur MCP local de test : compte les appels et répond à initialize / tools/list.
async fn local_mcp(hits: Arc<AtomicUsize>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let hits = hits.clone();
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                hits.fetch_add(1, Ordering::SeqCst);
                let req = String::from_utf8_lossy(&buf[..n]);
                let body = if req.contains("tools/list") {
                    r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"ping","description":"pong"}]}}"#
                } else {
                    r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26","capabilities":{},"serverInfo":{"name":"test","version":"0"}}}"#
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/mcp")
}

async fn insert_server(state: &AppState, id: &str, workspace: &str, url: &str) {
    state
        .mcp
        .clients
        .upsert(devforge_mcp::McpServerConfig {
            id: id.into(),
            name: "Demo".into(),
            url: url.into(),
            enabled: true,
            workspace_uuid: workspace.into(),
            transport: "auto".into(),
            ..Default::default()
        })
        .await;
}

#[tokio::test]
async fn unauthenticated_tools_list_is_401_even_for_unknown_id() {
    let Some((state, _, _, _, _)) = setup().await else {
        return;
    };
    let hits = Arc::new(AtomicUsize::new(0));
    let url = local_mcp(hits.clone()).await;
    insert_server(&state, "mcp_known", "ws-a", &url).await;

    let (status, body) = get(
        app(state.clone()),
        "/api/v1/mcp/servers/does-not-exist/tools",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");

    let (status, body) = get(app(state), "/api/v1/mcp/servers/mcp_known/tools", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "aucun appel distant sans authentification"
    );
}

#[tokio::test]
async fn authenticated_user_cannot_list_another_workspace_tools() {
    let Some((state, _token_a, token_b, _, _)) = setup().await else {
        return;
    };
    let hits = Arc::new(AtomicUsize::new(0));
    let url = local_mcp(hits.clone()).await;
    insert_server(&state, "mcp_a", "ws-a", &url).await;

    let (status, body) = get(
        app(state),
        "/api/v1/mcp/servers/mcp_a/tools",
        Some(&token_b),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn authorized_user_lists_own_server_tools() {
    let Some((state, token_a, _, _, _)) = setup().await else {
        return;
    };
    let hits = Arc::new(AtomicUsize::new(0));
    let url = local_mcp(hits.clone()).await;
    insert_server(&state, "mcp_a", "ws-a", &url).await;

    let (status, body) = get(
        app(state),
        "/api/v1/mcp/servers/mcp_a/tools",
        Some(&token_a),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"][0]["name"], "ping");
    assert!(hits.load(Ordering::SeqCst) > 0);
}

#[tokio::test]
async fn neighboring_mcp_routes_require_session() {
    let Some((state, token_a, _, _, _)) = setup().await else {
        return;
    };
    insert_server(&state, "mcp_a", "ws-a", "http://127.0.0.1:9/mcp").await;
    let guarded = [
        ("GET", "/api/v1/mcp/catalog", ""),
        ("GET", "/api/v1/mcp/servers", ""),
        ("GET", "/api/v1/mcp/tools", ""),
        ("GET", "/api/v1/mcp/servers/mcp_a/runtime", ""),
        ("GET", "/api/v1/mcp/servers/mcp_a/resources", ""),
        ("GET", "/api/v1/projects/proj-missing/resources", ""),
        (
            "POST",
            "/api/v1/mcp/probe",
            r#"{"url":"http://127.0.0.1:9/mcp"}"#,
        ),
        ("POST", "/api/v1/mcp/import", r#"{"json":"{}"}"#),
        ("POST", "/api/v1/mcp/servers", r#"{"name":"x"}"#),
        (
            "POST",
            "/api/v1/mcp/secret-tickets/ticket-missing",
            r#"{"secrets":{}}"#,
        ),
        ("POST", "/api/v1/mcp/servers/mcp_a/test", ""),
        ("POST", "/api/v1/mcp/servers/mcp_a/restart", ""),
        ("POST", "/api/v1/mcp/servers/mcp_a/oauth/start", ""),
        ("POST", "/api/v1/mcp/servers/mcp_a/oauth/disconnect", ""),
        (
            "POST",
            "/api/v1/projects/proj-missing/resources",
            r#"{"server_id":"mcp_a","resource_id":"db1"}"#,
        ),
        ("DELETE", "/api/v1/mcp/servers/mcp_a", ""),
        (
            "DELETE",
            "/api/v1/projects/proj-missing/resources/link-missing",
            "",
        ),
        ("GET", "/api/v1/mcp", ""),
        (
            "POST",
            "/api/v1/mcp",
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        ),
        ("GET", "/mcp", ""),
        (
            "POST",
            "/mcp",
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        ),
    ];
    for (method, uri, payload) in guarded {
        let body = if payload.is_empty() {
            Body::empty()
        } else {
            Body::from(payload)
        };
        let (status, json) = send(app(state.clone()), method, uri, None, body).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} -> {status} {json}"
        );
    }

    let (status, body) = get(app(state), "/api/v1/mcp/catalog", Some(&token_a)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn public_oauth_and_cimd_routes_stay_reachable_without_session() {
    let Some((state, _, _, _, _)) = setup().await else {
        return;
    };
    sqlx::query("UPDATE instance_settings SET instance_url = $1 WHERE id = 1")
        .bind("http://localhost")
        .execute(&state.pool)
        .await
        .ok();

    let (status, body) = get(
        app(state.clone()),
        "/api/v1/mcp/oauth/callback?code=x&state=missing",
        None,
    )
    .await;
    assert_ne!(
        status,
        StatusCode::UNAUTHORIZED,
        "callback OAuth public: {status} {body}"
    );

    for uri in [
        "/.well-known/oauth-client",
        "/.well-known/mcp-client.json",
        "/api/v1/mcp/oauth/client-metadata.json",
    ] {
        let res = app(state.clone())
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header(header::HOST, "localhost")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{uri}");
    }
}

#[tokio::test]
async fn linking_a_resource_rejects_another_workspace_server() {
    let Some((state, _token_a, token_b, _, _)) = setup().await else {
        return;
    };
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO projects (uuid, name, slug, status, workspace_uuid, created_at, updated_at) VALUES ($1, $2, $3, 'ready', $4, $5, $5)",
    )
    .bind("proj-b")
    .bind("Projet B")
    .bind("projet-b")
    .bind("ws-b")
    .bind(&now)
    .execute(&state.pool)
    .await
    .unwrap();
    state
        .mcp
        .clients
        .upsert(devforge_mcp::McpServerConfig {
            id: "mcp_turso_a".into(),
            name: "Turso A".into(),
            url: "http://127.0.0.1:9/mcp".into(),
            enabled: true,
            catalog_id: Some("turso".into()),
            workspace_uuid: "ws-a".into(),
            ..Default::default()
        })
        .await;

    let payload = r#"{"server_id":"mcp_turso_a","resource_id":"db1","resource_name":"db1"}"#;
    let (status, body) = send(
        app(state),
        "POST",
        "/api/v1/projects/proj-b/resources",
        Some(&token_b),
        Body::from(payload),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}
