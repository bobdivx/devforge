use crate::config::HostConfig;
use crate::jail::Jail;
use crate::ops::{execute, HostOp};
use crate::{read_token, token_eq};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

#[derive(Clone)]
struct App {
    token: String,
    jail: Jail,
}

pub async fn serve(cfg: HostConfig) -> Result<(), String> {
    serve_with_shutdown(cfg, std::future::pending()).await
}

pub async fn serve_with_shutdown(
    cfg: HostConfig,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<(), String> {
    let token = read_token(&cfg.token_file).map_err(|e| {
        format!(
            "Jeton illisible ({}) : {e}",
            cfg.token_file.display()
        )
    })?;
    if token.len() < 16 {
        return Err("Le jeton de l'agent hôte est trop court.".into());
    }
    let jail = Jail::new(&cfg.allowed_roots)?;
    if let Some(parent) = cfg.socket.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if cfg.socket.exists() {
        std::fs::remove_file(&cfg.socket).map_err(|e| e.to_string())?;
    }
    let listener = tokio::net::UnixListener::bind(&cfg.socket).map_err(|e| {
        format!("Impossible d'écouter sur {} : {e}", cfg.socket.display())
    })?;
    let mode = std::fs::Permissions::from_mode(0o660);
    std::fs::set_permissions(&cfg.socket, mode).map_err(|e| e.to_string())?;

    let app = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/v1/op", post(handle_op))
        .with_state(Arc::new(App { token, jail }));

    tracing::info!(socket = %cfg.socket.display(), "agent hôte prêt");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
        .map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&cfg.socket);
    Ok(())
}

// Les permissions du socket restent volontairement limitées au propriétaire et au groupe.

async fn handle_op(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(op): Json<HostOp>,
) -> impl IntoResponse {
    let provided = bearer(&headers);
    if !token_eq(&provided, &app.token) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({"ok": false, "error": "jeton invalide"})),
        );
    }
    let reply = execute(&app.jail, op).await;
    (StatusCode::OK, Json(serde_json::to_value(reply).unwrap_or_else(|_| serde_json::json!({"ok": false}))))
}

fn bearer(headers: &HeaderMap) -> String {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("")
        .trim()
        .to_string()
}
