use crate::config::HostConfig;
use crate::ipc::IpcListener;
use crate::jail::Jail;
use crate::ops::{execute, HostOp, HostReply};
use crate::{read_token, token_eq};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Clone)]
struct App {
    token: String,
    state: Arc<RwLock<(Vec<PathBuf>, Jail)>>,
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
    let state = Arc::new(RwLock::new((cfg.allowed_roots.clone(), jail)));

    let app = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/v1/op", post(handle_op))
        .with_state(Arc::new(App { token, state }));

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
    let reply = match op {
        HostOp::Grant { path, all } => {
            let target = if all {
                #[cfg(unix)]
                {
                    PathBuf::from("/")
                }
                #[cfg(windows)]
                {
                    PathBuf::from(r"C:\")
                }
            } else {
                let raw = path.trim();
                if raw.is_empty() {
                    return (
                        StatusCode::OK,
                        Json(serde_json::json!({"ok": false, "error": "Chemin manquant."})),
                    );
                }
                PathBuf::from(raw)
            };
            let canonical = match std::fs::canonicalize(&target) {
                Ok(p) => p,
                Err(e) => {
                    return (
                        StatusCode::OK,
                        Json(serde_json::json!({"ok": false, "error": format!("Chemin inaccessible ({}) : {e}", target.display())})),
                    );
                }
            };
            let mut guard = app.state.write().await;
            if !guard.0.iter().any(|p| p == &canonical) {
                guard.0.push(canonical);
            }
            let next_roots = guard.0.clone();
            match Jail::new(&next_roots) {
                Ok(next_jail) => {
                    guard.1 = next_jail;
                    let roots: Vec<String> =
                        next_roots.iter().map(|p| p.display().to_string()).collect();
                    HostReply {
                        ok: true,
                        error: None,
                        data: serde_json::json!({ "allowed_roots": roots }),
                    }
                }
                Err(e) => HostReply {
                    ok: false,
                    error: Some(e),
                    data: serde_json::json!({}),
                },
            }
        }
        other => {
            let jail = app.state.read().await.1.clone();
            execute(&jail, other).await
        }
    };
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
