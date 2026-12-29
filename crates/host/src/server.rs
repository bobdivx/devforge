use crate::config::HostConfig;
use crate::ipc::IpcListener;
use crate::jail::Jail;
use crate::ops::{execute, HostOp};
use crate::{read_token, token_eq};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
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
    let listener = IpcListener::bind(&cfg.socket)?;
    let endpoint = listener.endpoint().to_path_buf();

    let app = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/v1/op", post(handle_op))
        .with_state(Arc::new(App { token, jail }));

    tracing::info!(socket = %endpoint.display(), "agent hôte prêt");
    let result = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
        .map_err(|e| e.to_string());
    #[cfg(unix)]
    {
        let _ = std::fs::remove_file(&endpoint);
    }
    result
}

// Unix : 0660 sur le socket. Windows : DACL propriétaire + refus des clients distants.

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
