use crate::auth_routes::{bearer_from, current_workspace, resolve_auth, user_team};
use crate::routes::ApiError;
use crate::state::{AppState, Project};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::{engine::general_purpose, Engine as _};
use chrono::Utc;
use devforge_auth::{has_ability, ABILITY_READ, ABILITY_WRITE};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use uuid::Uuid;

/// Résout l'URL publique de l'instance dans cet ordre :
/// 1. `instance_url` depuis DB (settings)
/// 2. Dérivé depuis request headers (Host + X-Forwarded-Proto/Forwarded)
/// 3. APP_URL env (fallback optionnel)
///
/// Retourne une erreur seulement si aucune source ne fournit une URL HTTPS valide
/// (ou localhost pour dev).
pub(crate) async fn resolve_public_base_url(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<String, ApiError> {
    // 1. Essayer instance_url depuis DB
    if let Ok(row) =
        sqlx::query_as::<_, (String,)>("SELECT instance_url FROM instance_settings WHERE id = 1")
            .fetch_one(&state.pool)
            .await
    {
        let url = row.0.trim().trim_end_matches('/');
        if !url.is_empty()
            && (url.starts_with("https://")
                || url.starts_with("http://localhost")
                || url.starts_with("http://127.0.0.1"))
        {
            return Ok(url.to_string());
        }
    }

    // 2. Dériver depuis Host + X-Forwarded-Proto/Forwarded
    if let Some(host) = headers.get("host").and_then(|h| h.to_str().ok()) {
        let scheme = if let Some(proto) = headers
            .get("x-forwarded-proto")
            .and_then(|p| p.to_str().ok())
        {
            proto
        } else if let Some(fwd) = headers.get("forwarded").and_then(|f| f.to_str().ok()) {
            // Parser "Forwarded: proto=https;host=..."
            if fwd.contains("proto=https") {
                "https"
            } else if fwd.contains("proto=http") {
                "http"
            } else {
                "http"
            }
        } else {
            "http"
        };

        let derived = format!("{}://{}", scheme, host);
        let trimmed = derived.trim_end_matches('/');

        if trimmed.starts_with("https://")
            || trimmed.starts_with("http://localhost")
            || trimmed.starts_with("http://127.0.0.1")
        {
            return Ok(trimmed.to_string());
        }
    }

    // 3. Fallback APP_URL (optionnel)
    if let Ok(app_url) = std::env::var("APP_URL") {
        let url = app_url.trim().trim_end_matches('/');
        if !url.is_empty()
            && (url.starts_with("https://")
                || url.starts_with("http://localhost")
                || url.starts_with("http://127.0.0.1"))
        {
            return Ok(url.to_string());
        }
    }

    // Échec : aucune source valide
    Err(ApiError {
        status: axum::http::StatusCode::INTERNAL_SERVER_ERROR,
        message: "Impossible de déterminer l'URL publique de l'instance. Configure le domaine public dans Settings → Domaine (instance_url), ou assure-toi que les headers Host/X-Forwarded-Proto sont corrects, ou définis APP_URL en variable d'environnement.".into(),
    })
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/mcp/catalog", get(list_catalog))
        .route("/api/v1/mcp/probe", post(probe_mcp_url))
        .route("/api/v1/mcp/import", post(import_mcp_json))
        .route("/api/v1/mcp/secret-tickets/{id}", post(complete_secret_ticket))
        .route(
            "/api/v1/mcp/servers",
            get(list_mcp_servers).post(upsert_mcp_server),
        )
        .route("/api/v1/mcp/servers/{id}", delete(delete_mcp_server))
        .route("/api/v1/mcp/servers/{id}/tools", get(list_mcp_remote_tools))
        .route("/api/v1/mcp/servers/{id}/test", post(test_mcp_server))
        .route("/api/v1/mcp/servers/{id}/runtime", get(mcp_stdio_runtime))
        .route("/api/v1/mcp/servers/{id}/restart", post(restart_mcp_stdio))
        .route(
            "/api/v1/mcp/servers/{id}/resources",
            get(list_mcp_resources),
        )
        .route("/api/v1/mcp/tools", get(list_local_mcp_tools))
        .route(
            "/api/v1/mcp",
            post(mcp_jsonrpc).get(mcp_get).delete(mcp_get),
        )
        .route("/mcp", post(mcp_jsonrpc).get(mcp_get).delete(mcp_get))
        .route(
            "/api/v1/projects/{uuid}/resources",
            get(list_project_resources).post(link_project_resource),
        )
        .route(
            "/api/v1/projects/{uuid}/resources/{link_id}",
            delete(unlink_project_resource),
        )
        // OAuth MCP routes
        .route(
            "/api/v1/mcp/servers/{id}/oauth/start",
            post(start_oauth_flow),
        )
        .route("/api/v1/mcp/oauth/callback", get(oauth_callback))
        .route(
            "/api/v1/mcp/servers/{id}/oauth/disconnect",
            post(disconnect_oauth),
        )
        // Client ID Metadata Document (CIMD)
        .route("/.well-known/oauth-client", get(oauth_client_metadata))
        .route("/.well-known/mcp-client.json", get(oauth_client_metadata))
        .route(
            "/api/v1/mcp/oauth/client-metadata.json",
            get(oauth_client_metadata),
        )
}

async fn workspace_uuid(state: &AppState, headers: &HeaderMap) -> Result<String, ApiError> {
    let (_user, team) = current_workspace(state, headers)
        .await
        .map_err(|(status, Json(v))| ApiError {
            status,
            message: v
                .get("error")
                .and_then(|e| e.as_str())
                .unwrap_or("auth")
                .to_string(),
        })?;
    Ok(team.uuid)
}

/// Charge un serveur MCP visible depuis le workspace de l'appelant.
/// Même règle que `test` / `runtime` / `restart` / `resources` : workspace vide = serveur historique partagé.
async fn workspace_mcp_server(
    state: &AppState,
    headers: &HeaderMap,
    id: &str,
    missing: &str,
) -> Result<(String, devforge_mcp::McpServerConfig), ApiError> {
    let ws = workspace_uuid(state, headers).await?;
    let server = state
        .mcp
        .clients
        .get(id)
        .await
        .ok_or_else(|| ApiError::not_found(missing))?;
    if !server.workspace_uuid.is_empty() && server.workspace_uuid != ws {
        return Err(ApiError::not_found(missing));
    }
    Ok((ws, server))
}

async fn list_catalog(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let _ = workspace_uuid(&state, &headers).await?;
    Ok(Json(devforge_mcp::catalog_as_json()))
}

#[derive(Deserialize)]
struct ProbeBody {
    url: String,
    #[serde(default)]
    headers: HashMap<String, String>,
    transport: Option<String>,
}

async fn probe_mcp_url(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ProbeBody>,
) -> Result<Json<Value>, ApiError> {
    let _ = workspace_uuid(&state, &headers).await?;
    let result =
        devforge_mcp::probe_remote(&body.url, body.headers, body.transport.as_deref()).await;
    let mut value = serde_json::to_value(&result).unwrap_or_else(|_| json!({}));
    if let Some(obj) = value.as_object_mut() {
        obj.remove("headers");
    }
    Ok(Json(json!({ "data": value })))
}

#[derive(Deserialize)]
struct ImportBody {
    #[serde(default)]
    json: Option<String>,
    #[serde(default)]
    mcp_json: Option<Value>,
    #[serde(default)]
    save: Option<bool>,
}

async fn import_mcp_json(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ImportBody>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace_uuid(&state, &headers).await?;
    let parsed = if let Some(raw) = body.json.as_deref().filter(|s| !s.trim().is_empty()) {
        devforge_mcp::parse_mcp_json(raw).map_err(ApiError::message)?
    } else if let Some(v) = body.mcp_json.as_ref() {
        devforge_mcp::parse_mcp_json_value(v).map_err(ApiError::message)?
    } else {
        return Err(ApiError::message("Colle un bloc mcp.json."));
    };
    let save = body.save.unwrap_or(true);
    let mut imported = Vec::new();
    if save {
        for remote in &parsed.remote {
            let cfg = state
                .mcp
                .clients
                .upsert(devforge_mcp::McpServerConfig {
                    name: remote.name.clone(),
                    url: remote.url.clone(),
                    enabled: true,
                    headers: remote.headers.clone(),
                    catalog_id: Some("custom".into()),
                    workspace_uuid: ws.clone(),
                    transport: if remote.transport.is_empty() {
                        "auto".into()
                    } else {
                        remote.transport.clone()
                    },
                    ..Default::default()
                })
                .await;
            persist_mcp(&state, &cfg).await?;
            imported.push(cfg.public_view());
        }
        for local in &parsed.stdio {
            let cfg = state
                .mcp
                .clients
                .upsert(devforge_mcp::McpServerConfig {
                    name: local.name.clone(),
                    enabled: true,
                    catalog_id: Some("custom".into()),
                    workspace_uuid: ws.clone(),
                    transport: "stdio".into(),
                    command: if local.command.trim().is_empty() {
                        None
                    } else {
                        Some(local.command.clone())
                    },
                    args: local.args.clone(),
                    env: local.env.clone(),
                    docker_image: local.docker_image.clone(),
                    ..Default::default()
                })
                .await;
            persist_mcp(&state, &cfg).await?;
            imported.push(cfg.public_view());
        }
    }
    Ok(Json(json!({
        "data": {
            "imported": imported,
            "remote": parsed.remote.iter().map(|r| json!({
                "name": r.name,
                "url": r.url,
                "transport": r.transport,
                "header_keys": r.headers.keys().cloned().collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "stdio": parsed.stdio.iter().map(|s| json!({
                "name": s.name,
                "command": s.command,
                "args": s.args,
                "docker_image": s.docker_image,
                "env_keys": s.env.keys().cloned().collect::<Vec<_>>(),
                "transport": "stdio",
            })).collect::<Vec<_>>(),
            "skipped_stdio": parsed.skipped_stdio,
            "skipped_other": parsed.skipped_other,
            "stdio_notice": "",
        }
    })))
}

async fn list_mcp_servers(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace_uuid(&state, &headers).await?;
    let servers = state.mcp.clients.list_for_workspace(&ws).await;
    let mut data = Vec::new();
    for server in servers {
        let mut view = server.public_view();
        if server.is_stdio() {
            if let Ok(status) = state.mcp.clients.stdio_status(&server.id).await {
                if let Some(obj) = view.as_object_mut() {
                    obj.insert(
                        "runtime".into(),
                        serde_json::to_value(status).unwrap_or(json!({})),
                    );
                }
            }
        }
        data.push(view);
    }
    Ok(Json(json!({ "data": data })))
}

/// Range un champ de formulaire : en-tête d'auth, secret, ou métadonnée.
/// `auth_header` et `header:Nom` deviennent des en-têtes HTTP, jamais des métadonnées visibles.
pub(crate) fn route_mcp_field(
    key: &str,
    value: &str,
    secret: bool,
    headers: &mut HashMap<String, String>,
    secrets: &mut HashMap<String, String>,
    meta: &mut HashMap<String, String>,
) {
    let value = value.trim();
    if value.is_empty() || devforge_shared::redact::is_masked_placeholder(value) {
        return;
    }
    if key == "auth_header" || key.eq_ignore_ascii_case("authorization") {
        headers.insert("Authorization".into(), value.to_string());
        return;
    }
    if let Some(name) = key.strip_prefix("header:") {
        let name = name.trim();
        if !name.is_empty() {
            let canonical = if name.eq_ignore_ascii_case("authorization") {
                "Authorization".to_string()
            } else {
                name.to_string()
            };
            headers.insert(canonical, value.to_string());
        }
        return;
    }
    if secret {
        secrets.insert(key.to_string(), value.to_string());
    } else {
        meta.insert(key.to_string(), value.to_string());
    }
}

#[derive(Deserialize)]
pub struct UpsertMcpBody {
    pub id: Option<String>,
    pub catalog_id: Option<String>,
    pub name: Option<String>,
    pub url: Option<String>,
    pub enabled: Option<bool>,
    pub headers: Option<HashMap<String, String>>,
    pub meta: Option<HashMap<String, String>>,
    pub secrets: Option<HashMap<String, String>>,
    pub fields: Option<HashMap<String, String>>,
    pub transport: Option<String>,
    pub oauth_client_id: Option<String>,
    pub oauth_client_secret: Option<String>,
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    pub env: Option<HashMap<String, String>>,
    pub docker_image: Option<String>,
}

async fn upsert_mcp_server(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<UpsertMcpBody>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace_uuid(&state, &headers).await?;
    let mut fields = body.fields.unwrap_or_default();
    let catalog_id = body
        .catalog_id
        .or_else(|| fields.remove("catalog_id"))
        .filter(|s| !s.is_empty());

    let preset = catalog_id.as_deref().and_then(devforge_mcp::find_preset);

    use devforge_shared::redact::is_masked_placeholder;
    // Masked placeholders sent back by a client (`***`, `ghp_…abcd`) are
    // dropped here so the stored values below are kept.
    fields.retain(|_, v| !is_masked_placeholder(v));
    let mut secrets = body.secrets.unwrap_or_default();
    secrets.retain(|_, v| !is_masked_placeholder(v));
    let mut meta = body.meta.unwrap_or_default();
    meta.retain(|_, v| !is_masked_placeholder(v));
    let headers_sent = body.headers.is_some();
    let mut headers_map = body.headers.unwrap_or_default();
    let mut url = body.url.unwrap_or_default();
    if is_masked_placeholder(&url) {
        url = String::new();
    }
    let mut name = body.name.unwrap_or_default();

    if let Some(ref p) = preset {
        if name.trim().is_empty() {
            name = p.name.clone();
        }
        if url.trim().is_empty() {
            if let Some(u) = fields.remove("url") {
                url = u;
            } else if let Some(ref d) = p.default_url {
                url = d.clone();
            }
        }
        for f in &p.fields {
            if f.key == "url" || f.key == "name" {
                continue;
            }
            if let Some(val) = fields.remove(&f.key) {
                route_mcp_field(
                    &f.key,
                    &val,
                    f.secret,
                    &mut headers_map,
                    &mut secrets,
                    &mut meta,
                );
            }
        }
    } else {
        if let Some(u) = fields.remove("url") {
            url = u;
        }
        if let Some(n) = fields.remove("name") {
            name = n;
        }
        for (k, v) in &fields {
            let secret = k.contains("token") || k.contains("key") || k.contains("secret");
            route_mcp_field(k, v, secret, &mut headers_map, &mut secrets, &mut meta);
        }
    }

    if name.trim().is_empty() {
        return Err(ApiError::message("name requis"));
    }

    let mut command = body
        .command
        .clone()
        .or_else(|| fields.remove("command"))
        .unwrap_or_default();
    let mut args = body.args.clone().unwrap_or_default();
    if args.is_empty() {
        if let Some(raw) = fields.remove("args") {
            args = parse_stdio_args(&raw);
        }
    }
    let mut env_map = body.env.clone().unwrap_or_default();
    env_map.retain(|_, v| !is_masked_placeholder(v));
    if env_map.is_empty() {
        if let Some(raw) = fields.remove("env") {
            env_map = parse_stdio_env(&raw);
        }
    }
    let mut docker_image = body
        .docker_image
        .clone()
        .or_else(|| fields.remove("docker_image"))
        .unwrap_or_default();

    let existing_id = body.id.clone().unwrap_or_default();
    let mut oauth = (String::new(), String::new(), String::new(), String::new());
    let mut transport = body
        .transport
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "auto".into());
    let mut oauth_client_id = body.oauth_client_id.clone().unwrap_or_default();
    let mut oauth_client_secret = body.oauth_client_secret.clone().unwrap_or_default();
    if is_masked_placeholder(&oauth_client_secret) {
        oauth_client_secret.clear();
    }
    let mut oauth_token_endpoint = String::new();
    let mut oauth_registration = String::new();
    if let Some(v) = fields.remove("oauth_client_id") {
        if oauth_client_id.is_empty() {
            oauth_client_id = v;
        }
    }
    if let Some(v) = fields.remove("oauth_client_secret") {
        if oauth_client_secret.is_empty() && !is_masked_placeholder(&v) {
            oauth_client_secret = v;
        }
    }
    if let Some(v) = secrets.remove("oauth_client_secret") {
        if oauth_client_secret.is_empty() {
            oauth_client_secret = v;
        }
    }
    if let Some(v) = meta.remove("oauth_client_id") {
        if oauth_client_id.is_empty() {
            oauth_client_id = v;
        }
    }
    if !existing_id.is_empty() {
        if let Some(prev) = state.mcp.clients.get(&existing_id).await {
            if !prev.workspace_uuid.is_empty() && prev.workspace_uuid != ws {
                return Err(ApiError::not_found("mcp server"));
            }
            for (k, v) in prev.secrets {
                secrets.entry(k).or_insert(v);
            }
            for (k, v) in prev.meta {
                meta.entry(k).or_insert(v);
            }
            // Headers: keep the stored set when none is sent; a masked value
            // keeps the stored one; a placeholder for an unknown header is dropped.
            if headers_sent {
                headers_map = headers_map
                    .into_iter()
                    .filter_map(|(k, v)| {
                        if is_masked_placeholder(&v) {
                            prev.headers.get(&k).map(|p| (k, p.clone()))
                        } else {
                            Some((k, v))
                        }
                    })
                    .collect();
            } else {
                for (k, v) in prev.headers {
                    headers_map.entry(k).or_insert(v);
                }
            }
            if url.trim().is_empty() {
                url = prev.url;
            }
            // Editing a server must not disconnect its OAuth session.
            oauth = (
                prev.oauth_access_token,
                prev.oauth_refresh_token,
                prev.oauth_expires_at,
                prev.oauth_scopes,
            );
            if body.transport.is_none() {
                transport = prev.transport;
            }
            if command.trim().is_empty() {
                command = prev.command.clone().unwrap_or_default();
            }
            if args.is_empty() {
                args = prev.args.clone();
            }
            if docker_image.trim().is_empty() {
                docker_image = prev.docker_image.clone().unwrap_or_default();
            }
            for (k, v) in prev.env {
                env_map.entry(k).or_insert(v);
            }
            if oauth_client_id.is_empty() {
                oauth_client_id = prev.oauth_client_id;
            }
            if oauth_client_secret.is_empty() {
                oauth_client_secret = prev.oauth_client_secret;
            }
            oauth_token_endpoint = prev.oauth_token_endpoint;
            oauth_registration = prev.oauth_registration;
        }
    }
    headers_map.retain(|_, v| !is_masked_placeholder(v));

    if !command.trim().is_empty() || !docker_image.trim().is_empty() {
        transport = "stdio".into();
    }
    if transport.eq_ignore_ascii_case("stdio") {
        let probe = devforge_mcp::McpServerConfig {
            name: name.clone(),
            transport: "stdio".into(),
            command: if command.trim().is_empty() {
                None
            } else {
                Some(command.trim().to_string())
            },
            args: args.clone(),
            env: env_map.clone(),
            docker_image: if docker_image.trim().is_empty() {
                None
            } else {
                Some(docker_image.trim().to_string())
            },
            ..Default::default()
        };
        devforge_mcp::validate_stdio_config(&probe).map_err(ApiError::message)?;
    }

    if !url.is_empty() {
        if let Some(tok) = secrets
            .get("api_token")
            .or_else(|| secrets.get("api_key"))
            .or_else(|| secrets.get("access_token"))
            .or_else(|| secrets.get("bot_token"))
            .or_else(|| secrets.get("token"))
            .or_else(|| secrets.get("auth_token"))
            .or_else(|| secrets.get("secret_key"))
            .or_else(|| secrets.get("integration_token"))
        {
            let bearer = if tok.starts_with("Bearer ") {
                tok.clone()
            } else {
                format!("Bearer {tok}")
            };
            headers_map.insert("Authorization".into(), bearer);
        }
    }

    let cfg = state
        .mcp
        .clients
        .upsert(devforge_mcp::McpServerConfig {
            id: existing_id,
            name: name.trim().to_string(),
            url: url.trim().to_string(),
            enabled: body.enabled.unwrap_or(true),
            headers: headers_map,
            catalog_id,
            meta,
            secrets,
            workspace_uuid: ws,
            oauth_access_token: oauth.0,
            oauth_refresh_token: oauth.1,
            oauth_expires_at: oauth.2,
            oauth_scopes: oauth.3,
            transport,
            oauth_client_id,
            oauth_client_secret,
            oauth_token_endpoint,
            oauth_registration,
            command: if command.trim().is_empty() {
                None
            } else {
                Some(command.trim().to_string())
            },
            args,
            env: env_map,
            docker_image: if docker_image.trim().is_empty() {
                None
            } else {
                Some(docker_image.trim().to_string())
            },
        })
        .await;
    let mut cfg = cfg;
    if cfg.oauth_scopes.trim().is_empty() {
        if let Some(scopes) = cfg.meta.get("oauth_scopes").cloned() {
            cfg.oauth_scopes = scopes;
            state.mcp.clients.upsert(cfg.clone()).await;
        }
    }

    persist_mcp(&state, &cfg).await?;
    Ok(Json(json!({ "data": cfg.public_view() })))
}

async fn delete_mcp_server(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace_uuid(&state, &headers).await?;
    if let Some(s) = state.mcp.clients.get(&id).await {
        if !s.workspace_uuid.is_empty() && s.workspace_uuid != ws {
            return Err(ApiError::not_found("mcp server"));
        }
    } else {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT workspace_uuid FROM mcp_servers WHERE id = $1")
                .bind(&id)
                .fetch_optional(&state.pool)
                .await
                .map_err(ApiError::from)?;
        if let Some((owner,)) = row {
            if !owner.is_empty() && owner != ws {
                return Err(ApiError::not_found("mcp server"));
            }
        }
    }
    let ok = state.mcp.clients.remove(&id).await;
    sqlx::query("DELETE FROM mcp_servers WHERE id = $1")
        .bind(&id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!({ "ok": ok })))
}

async fn list_mcp_remote_tools(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _ = workspace_mcp_server(&state, &headers, &id, "serveur MCP").await?;
    let tools = state
        .mcp
        .clients
        .list_remote_tools(&id)
        .await
        .map_err(|e| ApiError::message(e.to_string()))?;
    Ok(Json(json!({ "data": tools })))
}

async fn test_mcp_server(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace_uuid(&state, &headers).await?;
    let server = state
        .mcp
        .clients
        .get(&id)
        .await
        .ok_or_else(|| ApiError::not_found("serveur MCP"))?;
    if !server.workspace_uuid.is_empty() && server.workspace_uuid != ws {
        return Err(ApiError::not_found("serveur MCP"));
    }
    match state.mcp.clients.list_remote_tools(&id).await {
        Ok(tools) => {
            let n = tools.len();
            let message = if n == 0 {
                "Connexion établie, mais le serveur n'expose aucun outil.".to_string()
            } else if n == 1 {
                "Connexion établie. 1 outil.".to_string()
            } else {
                format!("Connexion établie. {n} outils.")
            };
            Ok(Json(json!({
                "data": {
                    "ok": true,
                    "message": message,
                    "tools": tools.into_iter().map(|t| json!({
                        "name": t.name,
                        "description": t.description.chars().take(240).collect::<String>(),
                    })).collect::<Vec<_>>(),
                }
            })))
        }
        Err(e) => {
            let mut data = json!({
                "ok": false,
                "message": devforge_shared::log_redact::redact_log_text(&e.to_string()),
            });
            if server.is_stdio() {
                if let Ok(status) = state.mcp.clients.stdio_status(&id).await {
                    data["runtime"] = serde_json::to_value(status).unwrap_or(json!({}));
                }
            }
            Ok(Json(json!({ "data": data })))
        }
    }
}

async fn mcp_stdio_runtime(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace_uuid(&state, &headers).await?;
    let server = state
        .mcp
        .clients
        .get(&id)
        .await
        .ok_or_else(|| ApiError::not_found("serveur MCP"))?;
    if !server.workspace_uuid.is_empty() && server.workspace_uuid != ws {
        return Err(ApiError::not_found("serveur MCP"));
    }
    let status = state
        .mcp
        .clients
        .stdio_status(&id)
        .await
        .map_err(|e| ApiError::message(e.to_string()))?;
    Ok(Json(json!({ "data": status })))
}

async fn restart_mcp_stdio(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace_uuid(&state, &headers).await?;
    let server = state
        .mcp
        .clients
        .get(&id)
        .await
        .ok_or_else(|| ApiError::not_found("serveur MCP"))?;
    if !server.workspace_uuid.is_empty() && server.workspace_uuid != ws {
        return Err(ApiError::not_found("serveur MCP"));
    }
    let status = state.mcp.clients.restart_stdio(&id).await.map_err(|e| {
        ApiError::message(devforge_shared::log_redact::redact_log_text(&e.to_string()))
    })?;
    Ok(Json(json!({ "data": status })))
}

fn parse_stdio_args(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.starts_with('[') {
        if let Ok(v) = serde_json::from_str::<Vec<String>>(trimmed) {
            return v;
        }
    }
    trimmed
        .lines()
        .flat_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                Vec::new()
            } else {
                vec![line.to_string()]
            }
        })
        .collect()
}

fn parse_stdio_env(raw: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if let Ok(map) = serde_json::from_str::<HashMap<String, String>>(raw.trim()) {
        return map;
    }
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            if !key.is_empty() {
                out.insert(key.to_string(), v.to_string());
            }
        }
    }
    out
}

async fn list_local_mcp_tools(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let _ = workspace_uuid(&state, &headers).await?;
    Ok(Json(
        json!({ "data": state.mcp.server.tools_list_payload().await }),
    ))
}

/// Publie les outils agent + les outils MCP de l'assistant personnel.
pub(crate) async fn advertise_local_tools(state: &AppState) {
    let mut tools = state.registry.definitions();
    tools.extend(crate::assistant_mcp::definitions());
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    state.mcp.server.set_tools(tools).await;
}

#[derive(Deserialize)]
struct JsonRpcRequest {
    #[serde(default)]
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    method: String,
    #[serde(default)]
    params: Option<Value>,
}

/// Versions du protocole MCP acceptées (la première = la plus récente).
const MCP_PROTOCOL_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Renvoie la version demandée si supportée, sinon la plus récente.
/// Sans version (anciens clients) : 2024-11-05, comme avant.
pub(crate) fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    match requested {
        Some(v) => MCP_PROTOCOL_VERSIONS
            .iter()
            .find(|x| **x == v)
            .copied()
            .unwrap_or(MCP_PROTOCOL_VERSIONS[0]),
        None => "2024-11-05",
    }
}

enum McpAuthError {
    Missing,
    Invalid,
    Other(ApiError),
}

/// Bearer accepté sur le MCP : session `df_…`, API token `dfat_…` ou access token OAuth `dfoa_…`.
async fn mcp_authenticate(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(crate::auth_routes::UserRow, Vec<String>), McpAuthError> {
    let token = bearer_from(headers).ok_or(McpAuthError::Missing)?;
    if token.starts_with(crate::mcp_oauth::ACCESS_TOKEN_PREFIX) {
        return match crate::mcp_oauth::resolve_access_token(&state.pool, &token).await {
            Ok(Some(found)) => Ok(found),
            Ok(None) => Err(McpAuthError::Invalid),
            Err(e) => Err(McpAuthError::Other(ApiError::from(e))),
        };
    }
    match resolve_auth(state, &token).await {
        Ok(Some(found)) => Ok(found),
        Ok(None) => Err(McpAuthError::Invalid),
        Err(err) => Err(McpAuthError::Other(ApiError::from_auth(err))),
    }
}

fn mcp_path(uri: &axum::http::Uri) -> &'static str {
    if uri.path().trim_end_matches('/') == "/mcp" {
        "/mcp"
    } else {
        "/api/v1/mcp"
    }
}

/// 401 + `WWW-Authenticate: Bearer resource_metadata=…` (découverte OAuth, RFC 9728).
async fn mcp_unauthorized(
    state: &AppState,
    headers: &HeaderMap,
    path: &str,
    invalid: bool,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let message = if invalid {
        "Token invalide ou expiré"
    } else {
        "Bearer token requis (dfat_… ou session)"
    };
    let mut res = ApiError {
        status: axum::http::StatusCode::UNAUTHORIZED,
        message: message.into(),
    }
    .into_response();
    if let Ok(base) = resolve_public_base_url(state, headers).await {
        if let Ok(v) = axum::http::HeaderValue::from_str(&crate::mcp_oauth::www_authenticate(
            &base, path, invalid,
        )) {
            res.headers_mut()
                .insert(axum::http::header::WWW_AUTHENTICATE, v);
        }
    }
    res
}

async fn mcp_auth_or_response(
    state: &AppState,
    headers: &HeaderMap,
    path: &str,
) -> Result<(crate::auth_routes::UserRow, Vec<String>), axum::response::Response> {
    use axum::response::IntoResponse;
    match mcp_authenticate(state, headers).await {
        Ok(found) => Ok(found),
        Err(McpAuthError::Missing) => Err(mcp_unauthorized(state, headers, path, false).await),
        Err(McpAuthError::Invalid) => Err(mcp_unauthorized(state, headers, path, true).await),
        Err(McpAuthError::Other(e)) => Err(e.into_response()),
    }
}

/// GET/DELETE sur l'endpoint MCP : pas de flux SSE serveur ni de session à fermer.
async fn mcp_get(
    State(state): State<AppState>,
    uri: axum::http::Uri,
    headers: HeaderMap,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if let Err(res) = mcp_auth_or_response(&state, &headers, mcp_path(&uri)).await {
        return res;
    }
    let mut res = (
        axum::http::StatusCode::METHOD_NOT_ALLOWED,
        Json(json!({"ok": false, "error": "Utilise POST (MCP Streamable HTTP, réponses JSON)"})),
    )
        .into_response();
    res.headers_mut().insert(
        axum::http::header::ALLOW,
        axum::http::HeaderValue::from_static("POST"),
    );
    res
}

/// Endpoint MCP (Streamable HTTP, réponses JSON) pour clients externes (Cursor, Claude, Grok…).
/// Auth : Bearer session `df_…`, API token `dfat_…` ou access token OAuth `dfoa_…`.
async fn mcp_jsonrpc(
    State(state): State<AppState>,
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let path = mcp_path(&uri);
    let (user, abilities) = match mcp_auth_or_response(&state, &headers, path).await {
        Ok(found) => found,
        Err(res) => return res,
    };
    let workspace = match user_team(&state, &user.uuid).await {
        Ok(Some(team)) => team.uuid,
        Ok(None) => {
            return ApiError {
                status: axum::http::StatusCode::FORBIDDEN,
                message: "Aucun workspace".into(),
            }
            .into_response()
        }
        Err(err) => return ApiError::from_auth(err).into_response(),
    };
    if !has_ability(&abilities, ABILITY_READ) {
        return ApiError {
            status: axum::http::StatusCode::FORBIDDEN,
            message: "Ability `read` requise".into(),
        }
        .into_response();
    }

    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return (
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") },
                })),
            )
                .into_response()
        }
    };

    let base = resolve_public_base_url(&state, &headers)
        .await
        .unwrap_or_default();
    if let Value::Array(items) = parsed {
        let mut out = Vec::new();
        for item in items {
            if let Some(resp) =
                mcp_handle_one(&state, &user.uuid, &abilities, &workspace, &base, item).await
            {
                out.push(resp);
            }
        }
        if out.is_empty() {
            return axum::http::StatusCode::ACCEPTED.into_response();
        }
        return Json(Value::Array(out)).into_response();
    }
    match mcp_handle_one(&state, &user.uuid, &abilities, &workspace, &base, parsed).await {
        Some(resp) => Json(resp).into_response(),
        None => axum::http::StatusCode::ACCEPTED.into_response(),
    }
}

/// Traite un message JSON-RPC. `None` = notification (réponse HTTP 202 sans corps).
pub(crate) async fn mcp_handle_one(
    state: &AppState,
    user_uuid: &str,
    abilities: &[String],
    workspace: &str,
    public_base: &str,
    raw: Value,
) -> Option<Value> {
    let body: JsonRpcRequest = match serde_json::from_value(raw) {
        Ok(b) => b,
        Err(e) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32600, "message": format!("Invalid Request: {e}") },
            }))
        }
    };
    if body.id.is_none() && body.method.starts_with("notifications/") {
        return None;
    }
    let id = body.id.clone().unwrap_or(Value::Null);
    let rpc_ok = |result: Value| {
        Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }))
    };
    let rpc_err = |code: i64, message: &str| {
        Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        }))
    };

    match body.method.as_str() {
        "initialize" => {
            let requested = body
                .params
                .as_ref()
                .and_then(|p| p.get("protocolVersion"))
                .and_then(|v| v.as_str());
            rpc_ok(json!({
                "protocolVersion": negotiate_protocol_version(requested),
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": crate::mcp_brand::server_info(public_base),
                "instructions": "DevForge : PaaS auto-hébergé. Outils pour lister les projets, lire/écrire des fichiers, déployer, lire les logs et vérifier la santé des applications. Outils assistant_* : bots, conversations, routines et souvenirs de l'assistant personnel du compte.",
            }))
        }
        "notifications/initialized" | "notifications/cancelled" => rpc_ok(json!({})),
        "ping" => rpc_ok(json!({})),
        "tools/list" => {
            let payload = state.mcp.server.tools_list_payload().await;
            let tools = payload.get("tools").cloned().unwrap_or_else(|| json!([]));
            // MCP expects inputSchema; our ToolDefinition uses `parameters`.
            let mapped: Vec<Value> = tools
                .as_array()
                .unwrap_or(&vec![])
                .iter()
                .map(|t| {
                    json!({
                        "name": t.get("name"),
                        "description": t.get("description"),
                        "inputSchema": t.get("inputSchema")
                            .or_else(|| t.get("parameters"))
                            .cloned()
                            .unwrap_or_else(|| json!({"type":"object","properties":{}})),
                    })
                })
                .collect();
            rpc_ok(json!({ "tools": mapped }))
        }
        "resources/list" => rpc_ok(json!({ "resources": [] })),
        "prompts/list" => rpc_ok(json!({ "prompts": [] })),
        "tools/call" => {
            if !has_ability(abilities, ABILITY_WRITE) {
                return rpc_err(-32001, "Ability `write` requise pour tools/call");
            }
            let params = body.params.clone().unwrap_or(json!({}));
            let name = params
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                return rpc_err(-32602, "params.name requis");
            }
            let mut arguments = params.get("arguments").cloned().unwrap_or(json!({}));
            if name == devforge_agent::GET_CONTAINER_LOGS {
                match scope_project_argument(state, workspace, &arguments).await {
                    Ok(uuid) => {
                        if let Some(obj) = arguments.as_object_mut() {
                            obj.remove("project");
                            obj.insert("project_uuid".into(), json!(uuid));
                        }
                    }
                    Err(msg) => {
                        return rpc_ok(json!({
                            "content": [{ "type": "text", "text": msg }],
                            "isError": true,
                        }))
                    }
                }
            }
            let executed = if crate::assistant_mcp::is_tool(&name) {
                crate::assistant_mcp::execute(state, user_uuid, workspace, &name, arguments).await
            } else {
                state
                    .registry
                    .execute(&name, arguments)
                    .await
                    .map_err(|e| e.to_string())
            };
            match executed {
                Ok(result) => {
                    crate::spec_routes::schedule_started_worker(state.clone(), &result);
                    let failed = result.get("ok").and_then(|v| v.as_bool()) == Some(false)
                        && crate::assistant_mcp::is_tool(&name);
                    rpc_ok(json!({
                        "content": [{
                            "type": "text",
                            "text": serde_json::to_string_pretty(&result).unwrap_or_else(|_| result.to_string()),
                        }],
                        "isError": failed,
                    }))
                }
                Err(e) => rpc_ok(json!({
                    "content": [{ "type": "text", "text": e }],
                    "isError": true,
                })),
            }
        }
        other => rpc_err(-32601, &format!("Method not found: {other}")),
    }
}

/// Résout `project` / `project_uuid` (UUID, slug ou nom) parmi les projets du workspace
/// de l'appelant : un outil MCP ne lit jamais un projet d'un autre workspace.
async fn scope_project_argument(
    state: &AppState,
    workspace: &str,
    arguments: &Value,
) -> Result<String, String> {
    let wanted = arguments
        .get("project_uuid")
        .or_else(|| arguments.get("project"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if wanted.is_empty() {
        return Err("project (UUID, slug ou nom) requis".into());
    }
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT uuid, COALESCE(workspace_uuid, '') FROM projects \
         WHERE uuid = $1 OR slug = $1 OR LOWER(name) = LOWER($1) \
         ORDER BY CASE WHEN uuid = $1 THEN 0 WHEN slug = $1 THEN 1 ELSE 2 END",
    )
    .bind(wanted)
    .fetch_all(&state.pool)
    .await
    .map_err(|e| format!("lecture projets : {e}"))?;
    pick_workspace_project(&rows, workspace)
        .ok_or_else(|| format!("Projet introuvable dans ce workspace : {wanted}"))
}

/// Premier projet visible depuis `workspace` (workspace vide = projet historique partagé).
pub(crate) fn pick_workspace_project(rows: &[(String, String)], workspace: &str) -> Option<String> {
    rows.iter()
        .find(|(_, ws)| ws.is_empty() || ws == workspace)
        .map(|(uuid, _)| uuid.clone())
}

async fn list_mcp_resources(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace_uuid(&state, &headers).await?;
    let server = state
        .mcp
        .clients
        .get(&id)
        .await
        .ok_or_else(|| ApiError::not_found("mcp server"))?;
    if !server.workspace_uuid.is_empty() && server.workspace_uuid != ws {
        return Err(ApiError::not_found("mcp server"));
    }
    let catalog = server.catalog_id.as_deref().unwrap_or("");
    if catalog == "turso" {
        // Essayer d'abord via MCP tools OAuth (préféré)
        if !server.oauth_access_token.is_empty() {
            match state
                .mcp
                .clients
                .call_remote_tool(&id, "list_databases", json!({}))
                .await
            {
                Ok(result) => {
                    // Le tool list_databases retourne { "databases": [...] }
                    let databases = result
                        .get("databases")
                        .or_else(|| result.get("content"))
                        .and_then(|c| {
                            if c.is_array() {
                                Some(c.clone())
                            } else if let Some(arr) = c.as_array() {
                                Some(json!(arr))
                            } else if let Some(s) = c.as_str() {
                                // Peut-être du JSON stringifié
                                serde_json::from_str::<Value>(s).ok().and_then(|v| {
                                    v.get("databases").or(Some(&v)).and_then(|d| {
                                        if d.is_array() {
                                            Some(d.clone())
                                        } else {
                                            None
                                        }
                                    })
                                })
                            } else {
                                None
                            }
                        })
                        .or_else(|| {
                            // Si result est directement un array
                            if result.is_array() {
                                Some(result.clone())
                            } else {
                                None
                            }
                        })
                        .unwrap_or_else(|| json!([]));

                    // Extraire org si présent (top-level ou dans chaque db)
                    let org_from_response = result
                        .get("organization")
                        .or_else(|| result.get("org"))
                        .or_else(|| result.get("organizationSlug"))
                        .and_then(|o| o.as_str())
                        .map(|s| s.to_string());

                    // Convertir en format attendu par le frontend
                    let dbs: Vec<Value> = databases
                        .as_array()
                        .unwrap_or(&vec![])
                        .iter()
                        .filter_map(|db| {
                            let name = db
                                .get("name")
                                .or_else(|| db.get("Name"))
                                .and_then(|n| n.as_str())?
                                .to_string();
                            let hostname = db
                                .get("hostname")
                                .or_else(|| db.get("Hostname"))
                                .and_then(|h| h.as_str())
                                .unwrap_or("")
                                .to_string();
                            if hostname.is_empty() {
                                return None;
                            }
                            let db_id = db
                                .get("dbId")
                                .or_else(|| db.get("DbId"))
                                .or_else(|| db.get("id"))
                                .and_then(|i| i.as_str())
                                .map(str::to_string);
                            let regions = db
                                .get("regions")
                                .and_then(|r| r.as_array())
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(|v| v.as_str().map(str::to_string))
                                        .collect()
                                })
                                .unwrap_or_else(|| Vec::new());

                            // Extraire org de chaque db si pas au top-level
                            let org = db
                                .get("organization")
                                .or_else(|| db.get("org"))
                                .or_else(|| db.get("organizationSlug"))
                                .and_then(|o| o.as_str())
                                .map(|s| s.to_string())
                                .or_else(|| org_from_response.clone());

                            let mut obj = json!({
                                "name": name,
                                "hostname": hostname,
                                "regions": regions,
                            });
                            if let Some(id) = db_id {
                                obj["db_id"] = json!(id);
                            }
                            if let Some(o) = org {
                                obj["organization"] = json!(o);
                            }
                            Some(obj)
                        })
                        .collect();

                    return Ok(Json(json!({
                        "ok": true,
                        "kind": "database",
                        "provider": "turso",
                        "data": dbs,
                    })));
                }
                Err(e) => {
                    // Si erreur OAuth, fallback vers Platform API si disponible
                    tracing::warn!(
                        "MCP OAuth list_databases failed, trying Platform API fallback: {}",
                        e
                    );
                }
            }
        }

        // Fallback: Platform API (ancien mode)
        let token = server
            .secrets
            .get("api_token")
            .map(String::as_str)
            .unwrap_or("");
        let org = server.meta.get("org").map(String::as_str).unwrap_or("");
        if token.is_empty() || org.is_empty() {
            return Err(ApiError::message(
                "Turso: Connecte-toi via OAuth (bouton « Se connecter avec OAuth » dans MCP → Turso) OU configure Platform API Token + org dans la section Avancé.".to_string()
            ));
        }
        let dbs = devforge_mcp::list_databases(token, org)
            .await
            .map_err(|e| ApiError::message(e.to_string()))?;
        return Ok(Json(json!({
            "ok": true,
            "kind": "database",
            "provider": "turso",
            "data": dbs,
        })));
    }
    Err(ApiError::message(format!(
        "Pas de ressources listables pour « {catalog} » — configure Turso pour lier des DBs"
    )))
}

#[derive(Deserialize)]
pub struct LinkResourceBody {
    pub server_id: String,
    pub resource_id: String,
    pub resource_name: Option<String>,
    pub hostname: Option<String>,
    pub org: Option<String>,
}

async fn link_project_resource(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
    Json(body): Json<LinkResourceBody>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace_uuid(&state, &headers).await?;
    let project = fetch_project_ws(&state, &uuid, &ws).await?;
    let server = state
        .mcp
        .clients
        .get(&body.server_id)
        .await
        .ok_or_else(|| ApiError::not_found("mcp server"))?;
    if !server.workspace_uuid.is_empty() && server.workspace_uuid != ws {
        return Err(ApiError::not_found("mcp server"));
    }
    if server.catalog_id.as_deref() != Some("turso") {
        return Err(ApiError::message(
            "Lien ressources supporté pour Turso pour l’instant",
        ));
    }

    let db_name = body
        .resource_name
        .clone()
        .unwrap_or_else(|| body.resource_id.clone());

    // Essayer d'abord via MCP tools OAuth (préféré)
    let (hostname, jwt, org_for_meta) = if !server.oauth_access_token.is_empty() {
        match link_turso_via_mcp(
            &state,
            &body.server_id,
            &db_name,
            body.hostname.as_deref(),
            body.org.as_deref(),
        )
        .await
        {
            Ok((h, j)) => (h, j, String::new()),
            Err(e) => {
                tracing::warn!("MCP OAuth link failed, trying Platform API fallback: {}", e);
                link_turso_via_platform_api(&state, &server, &db_name, &body).await?
            }
        }
    } else {
        link_turso_via_platform_api(&state, &server, &db_name, &body).await?
    };

    let libsql = devforge_mcp::libsql_url(&hostname);

    let env_pairs = [
        ("TURSO_DATABASE_URL", libsql.as_str()),
        ("TURSO_AUTH_TOKEN", jwt.as_str()),
        ("DATABASE_URL", libsql.as_str()),
        ("LIBSQL_URL", libsql.as_str()),
    ];
    for (key, value) in env_pairs {
        state
            .env
            .upsert(
                &project.uuid,
                devforge_env::EnvVar {
                    key: key.into(),
                    value: value.into(),
                    secret: true,
                    preview_allowed: false,
                },
            )
            .await
            .map_err(|e| ApiError::message(e.to_string()))?;
    }
    let with_auth = format!("{libsql}?authToken={jwt}");
    state
        .env
        .upsert(
            &project.uuid,
            devforge_env::EnvVar {
                key: "TURSO_DATABASE_URL_AUTH".into(),
                value: with_auth,
                secret: true,
                preview_allowed: false,
            },
        )
        .await
        .map_err(|e| ApiError::message(e.to_string()))?;

    let link_id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    let mut meta_map = serde_json::Map::new();
    meta_map.insert("hostname".to_string(), json!(hostname));
    meta_map.insert("libsql_url".to_string(), json!(libsql));
    if !org_for_meta.is_empty() {
        meta_map.insert("org".to_string(), json!(org_for_meta));
    }
    let meta = Value::Object(meta_map);
    sqlx::query(
        r#"
        INSERT INTO project_resource_links (id, project_uuid, provider, server_id, resource_id, resource_name, meta_json, created_at)
        VALUES ($1, $2, 'turso', $3, $4, $5, $6, $7)
        ON CONFLICT(project_uuid, provider, resource_id) DO UPDATE SET
            server_id = excluded.server_id,
            resource_name = excluded.resource_name,
            meta_json = excluded.meta_json
        "#,
    )
    .bind(&link_id)
    .bind(&project.uuid)
    .bind(&body.server_id)
    .bind(&body.resource_id)
    .bind(&db_name)
    .bind(meta.to_string())
    .bind(&now)
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;

    Ok(Json(json!({
        "ok": true,
        "provider": "turso",
        "database": db_name,
        "hostname": hostname,
        "env_keys": ["TURSO_DATABASE_URL", "TURSO_AUTH_TOKEN", "DATABASE_URL", "LIBSQL_URL", "TURSO_DATABASE_URL_AUTH"],
    })))
}

async fn list_project_resources(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace_uuid(&state, &headers).await?;
    let _ = fetch_project_ws(&state, &uuid, &ws).await?;
    let rows: Vec<(String, String, String, String, String, String, String)> = sqlx::query_as(
        "SELECT id, provider, server_id, resource_id, resource_name, meta_json, created_at FROM project_resource_links WHERE project_uuid = $1 ORDER BY created_at DESC",
    )
    .bind(&uuid)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::from)?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(
            |(id, provider, server_id, resource_id, resource_name, meta_json, created_at)| {
                let mut meta: Value = serde_json::from_str(&meta_json).unwrap_or(json!({}));
                if let Some(obj) = meta.as_object_mut() {
                    obj.remove("password");
                    obj.remove("replication_password");
                }
                json!({
                    "id": id,
                    "provider": provider,
                    "server_id": server_id,
                    "resource_id": resource_id,
                    "resource_name": resource_name,
                    "meta": meta,
                    "created_at": created_at,
                })
            },
        )
        .collect();
    Ok(Json(json!({ "data": data })))
}

async fn unlink_project_resource(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((uuid, link_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace_uuid(&state, &headers).await?;
    let _ = fetch_project_ws(&state, &uuid, &ws).await?;
    let res = sqlx::query("DELETE FROM project_resource_links WHERE id = $1 AND project_uuid = $2")
        .bind(&link_id)
        .bind(&uuid)
        .execute(&state.pool)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!({ "ok": res.rows_affected() > 0 })))
}

async fn fetch_project_ws(
    state: &AppState,
    uuid: &str,
    workspace_uuid: &str,
) -> Result<Project, ApiError> {
    let p = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE uuid = $1")
        .bind(uuid)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::not_found("project"))?;
    if !p.workspace_uuid.is_empty() && p.workspace_uuid != workspace_uuid {
        return Err(ApiError::not_found("project"));
    }
    Ok(p)
}

/// Démarrer le flux OAuth pour un serveur MCP
async fn start_oauth_flow(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace_uuid(&state, &headers).await?;
    let server = state
        .mcp
        .clients
        .get(&id)
        .await
        .ok_or_else(|| ApiError::not_found("mcp server"))?;

    if !server.workspace_uuid.is_empty() && server.workspace_uuid != ws {
        return Err(ApiError::not_found("mcp server"));
    }

    let catalog = server.catalog_id.clone().unwrap_or_default();

    // === CAS SPÉCIAL SLACK : Vérifier config AVANT toute tentative OAuth ===
    // Slack MCP ne supporte PAS Dynamic Client Registration (DCR/CIMD).
    // Docs: https://docs.slack.dev/ai/slack-mcp-server/
    // Exige un client_id + client_secret pré-enregistré d'une Slack App.
    if catalog == "slack" {
        let client_id_opt = server
            .secrets
            .get("client_id")
            .or_else(|| server.meta.get("client_id"));

        let client_secret_opt = server.secrets.get("client_secret");

        if client_id_opt.is_none() || client_secret_opt.is_none() {
            return Err(ApiError::message(
                "OAuth Slack requiert une Slack App pré-enregistrée. Crée une app sur https://api.slack.com/apps, configure les Redirect URLs (https://web.jeser.app/api/v1/mcp/oauth/callback) et les scopes user OAuth (search:read.public, chat:write, channels:history), puis renseigne le Client ID et Client Secret dans les champs ci-dessus avant de cliquer sur « Se connecter avec OAuth »."
            ));
        }
    }

    // Générer PKCE + state
    let verifier = devforge_mcp::generate_code_verifier();
    let challenge = devforge_mcp::code_challenge(&verifier);
    let state_param = devforge_mcp::generate_state();

    // Résoudre URL publique (DB settings, headers, ou APP_URL fallback)
    let app_url = resolve_public_base_url(&state, &headers).await?;
    let redirect_uri = format!("{}/api/v1/mcp/oauth/callback", app_url);

    // === CAS SPÉCIAL SLACK : OAuth pré-enregistré (pas de DCR) ===
    if catalog == "slack" {
        // Slack exige client_id + client_secret pré-enregistrés (pas de CIMD/DCR)
        let client_id = server
            .secrets
            .get("client_id")
            .or_else(|| server.meta.get("client_id"))
            .expect("client_id vérifié ci-dessus")
            .clone();

        let _client_secret = server
            .secrets
            .get("client_secret")
            .expect("client_secret vérifié ci-dessus")
            .clone();

        // Endpoints OAuth Slack (user tokens)
        let auth_endpoint = "https://slack.com/oauth/v2_user/authorize";
        let token_endpoint = "https://slack.com/api/oauth.v2.user.access";

        // Scopes Slack minimum pour MCP
        let scopes = vec!["search:read.public", "chat:write", "channels:history"];

        // Construire URL authorization manuellement (pas de build_authorization_url car on skip discovery)
        let mut params = vec![
            ("response_type", "code"),
            ("client_id", client_id.as_str()),
            ("redirect_uri", redirect_uri.as_str()),
            ("state", state_param.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
        ];
        let scope_str = scopes.join(" ");
        params.push(("scope", &scope_str));

        let query = params
            .into_iter()
            .map(|(k, v)| format!("{}={}", k, urlencoding::encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        let auth_url = format!("{}?{}", auth_endpoint, query);

        // Stocker état + token_endpoint pour callback
        let now = Utc::now();
        let expires_at = (now + chrono::Duration::minutes(10)).to_rfc3339();
        sqlx::query(
            r#"
            INSERT INTO mcp_oauth_pending (state, server_id, workspace_uuid, code_verifier, redirect_uri, auth_url, created_at, expires_at, token_endpoint)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            "#,
        )
        .bind(&state_param)
        .bind(&server.id)
        .bind(&ws)
        .bind(&verifier)
        .bind(&redirect_uri)
        .bind(&auth_url)
        .bind(now.to_rfc3339())
        .bind(expires_at)
        .bind(token_endpoint)
        .execute(&state.pool)
        .await
        .map_err(ApiError::from)?;

        return Ok(Json(json!({
            "auth_url": auth_url,
            "state": state_param,
        })));
    }

    // === FLUX GÉNÉRIQUE : découverte + CIMD / DCR / identifiants manuels ===
    if server.url.trim().is_empty() {
        return Err(ApiError::message("URL MCP vide — configure le serveur"));
    }
    let base_url = devforge_mcp::oauth_origin(&server.url).unwrap_or_else(|| server.url.clone());

    let (doc, prm) = devforge_mcp::discover_oauth_detailed(&base_url, &server.url)
        .await
        .map_err(|e| ApiError::message(format!("Découverte OAuth échouée : {}", e)))?;

    if doc.authorization_endpoint.is_none() || doc.token_endpoint.is_none() {
        return Err(ApiError::message(
            "Endpoints OAuth manquants dans le document de découverte",
        ));
    }

    let manual_id = server.resolved_oauth_client_id().unwrap_or_default();
    let mode = devforge_mcp::pick_registration_mode(&doc, &manual_id);
    let mut server = server;
    let client_id = match mode {
        devforge_mcp::ClientRegistrationMode::Cimd => {
            let id = devforge_mcp::cimd_client_id(&app_url);
            server.oauth_client_id = id.clone();
            server.oauth_client_secret.clear();
            server.oauth_registration = "cimd".into();
            id
        }
        devforge_mcp::ClientRegistrationMode::Dcr => {
            if !server.oauth_client_id.is_empty() && server.oauth_registration == "dcr" {
                server.oauth_client_id.clone()
            } else {
                let registered = devforge_mcp::register_client_dcr(
                    doc.registration_endpoint.as_deref().unwrap_or(""),
                    &redirect_uri,
                    "DevForge",
                )
                .await
                .map_err(|e| ApiError::message(format!("Enregistrement DCR : {e}")))?;
                server.oauth_client_id = registered.client_id.clone();
                server.oauth_client_secret = registered.client_secret;
                server.oauth_registration = "dcr".into();
                registered.client_id
            }
        }
        devforge_mcp::ClientRegistrationMode::Manual => {
            if manual_id.is_empty() {
                return Err(ApiError::message(
                    "Ce fournisseur n'accepte ni CIMD ni DCR. Renseigne un Client ID OAuth (et le secret si l'app est confidentielle), puis relance la connexion.",
                ));
            }
            server.oauth_client_id = manual_id.clone();
            server.oauth_registration = "manual".into();
            manual_id
        }
    };
    if let Some(endpoint) = doc.token_endpoint.clone() {
        server.oauth_token_endpoint = endpoint;
    }
    state.mcp.clients.upsert(server.clone()).await;
    persist_mcp(&state, &server).await?;

    let mut scope_owned: Vec<String> = Vec::new();
    if let Some(meta) = server.meta.get("oauth_scopes") {
        scope_owned.extend(meta.split_whitespace().map(str::to_string));
    }
    if scope_owned.is_empty() {
        if let Some(scopes) = doc.scopes_supported.clone() {
            scope_owned = scopes;
        } else if let Some(p) = prm.as_ref() {
            scope_owned = p.scopes_supported.clone().unwrap_or_default();
        }
    }
    if scope_owned.is_empty() && catalog == "turso" {
        scope_owned = vec!["read".into(), "write".into()];
    }
    let scope_refs: Vec<&str> = scope_owned.iter().map(String::as_str).collect();

    let auth_url = devforge_mcp::build_authorization_url_with_resource(
        &doc,
        &client_id,
        &redirect_uri,
        &state_param,
        &challenge,
        &scope_refs,
        Some(server.url.as_str()),
    )
    .map_err(|e| ApiError::message(format!("Construction URL OAuth : {}", e)))?;

    let now = Utc::now();
    let expires_at = (now + chrono::Duration::minutes(10)).to_rfc3339();
    let token_endpoint = doc.token_endpoint.clone().unwrap_or_default();
    sqlx::query(
        r#"
        INSERT INTO mcp_oauth_pending (state, server_id, workspace_uuid, code_verifier, redirect_uri, auth_url, created_at, expires_at, token_endpoint)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        "#,
    )
    .bind(&state_param)
    .bind(&server.id)
    .bind(&ws)
    .bind(&verifier)
    .bind(&redirect_uri)
    .bind(&auth_url)
    .bind(now.to_rfc3339())
    .bind(expires_at)
    .bind(&token_endpoint)
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;

    Ok(Json(json!({
        "auth_url": auth_url,
        "state": state_param,
        "registration": server.oauth_registration,
    })))
}

#[derive(Deserialize)]
struct OAuthCallbackQuery {
    code: String,
    state: String,
}

/// Callback OAuth : échanger code → access_token
async fn oauth_callback(
    State(state): State<AppState>,
    Query(params): Query<OAuthCallbackQuery>,
    headers: HeaderMap,
) -> Result<axum::response::Html<String>, ApiError> {
    // Récupérer l'état pending
    let row: Option<(String, String, String, String, String, String, String)> = sqlx::query_as(
        "SELECT server_id, workspace_uuid, code_verifier, redirect_uri, auth_url, expires_at, token_endpoint FROM mcp_oauth_pending WHERE state = $1",
    )
    .bind(&params.state)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::from)?;

    let (server_id, ws_uuid, verifier, redirect_uri, _auth_url, expires_at, stored_token_endpoint) =
        row.ok_or_else(|| ApiError::message("État OAuth invalide ou expiré"))?;

    // Vérifier expiration
    if let Ok(exp) = chrono::DateTime::parse_from_rfc3339(&expires_at) {
        if exp.timestamp() < chrono::Utc::now().timestamp() {
            let _ = sqlx::query("DELETE FROM mcp_oauth_pending WHERE state = $1")
                .bind(&params.state)
                .execute(&state.pool)
                .await;
            return Err(ApiError::message("État OAuth expiré"));
        }
    }

    // Charger le serveur MCP
    let mut server = state
        .mcp
        .clients
        .get(&server_id)
        .await
        .ok_or_else(|| ApiError::not_found("mcp server"))?;

    if !server.workspace_uuid.is_empty() && server.workspace_uuid != ws_uuid {
        return Err(ApiError::message("Workspace mismatch"));
    }

    let catalog = server.catalog_id.as_deref().unwrap_or("");

    // === CAS SPÉCIAL SLACK : OAuth avec client_secret ===
    if catalog == "slack" {
        let client_id = server
            .secrets
            .get("client_id")
            .or_else(|| server.meta.get("client_id"))
            .ok_or_else(|| ApiError::message("Slack OAuth : client_id manquant"))?
            .clone();

        let client_secret = server
            .secrets
            .get("client_secret")
            .ok_or_else(|| ApiError::message("Slack OAuth : client_secret manquant"))?
            .clone();

        // Utiliser token_endpoint stocké (Slack user token endpoint)
        let token_endpoint = if !stored_token_endpoint.is_empty() {
            stored_token_endpoint
        } else {
            "https://slack.com/api/oauth.v2.user.access".to_string()
        };

        // Échanger code → tokens avec client_secret (Slack exige client_secret en POST body)
        let token_resp = exchange_code_with_secret(
            &token_endpoint,
            &client_id,
            &client_secret,
            &redirect_uri,
            &params.code,
            &verifier,
        )
        .await
        .map_err(|e| ApiError::message(format!("Échange OAuth Slack échoué : {}", e.message)))?;

        // Calculer expiration
        let expires_at = if let Some(exp) = token_resp.expires_in {
            (Utc::now() + chrono::Duration::seconds(exp)).to_rfc3339()
        } else {
            String::new()
        };

        // Persister tokens
        server.oauth_access_token = token_resp.access_token;
        server.oauth_refresh_token = token_resp.refresh_token;
        server.oauth_expires_at = expires_at;
        server.oauth_scopes = token_resp.scope;

        state.mcp.clients.upsert(server.clone()).await;
        persist_mcp(&state, &server).await?;

        // Supprimer l'état pending
        let _ = sqlx::query("DELETE FROM mcp_oauth_pending WHERE state = $1")
            .bind(&params.state)
            .execute(&state.pool)
            .await;

        return Ok(axum::response::Html(success_html().to_string()));
    }

    // === FLUX GÉNÉRIQUE ===
    let token_endpoint = if !stored_token_endpoint.is_empty() {
        stored_token_endpoint.clone()
    } else if !server.oauth_token_endpoint.is_empty() {
        server.oauth_token_endpoint.clone()
    } else {
        let base_url =
            devforge_mcp::oauth_origin(&server.url).unwrap_or_else(|| server.url.clone());
        let doc = devforge_mcp::discover_oauth(&base_url, &server.url)
            .await
            .map_err(|e| ApiError::message(format!("Découverte OAuth : {}", e)))?;
        doc.token_endpoint
            .ok_or_else(|| ApiError::message("token_endpoint manquant"))?
    };

    let app_url = resolve_public_base_url(&state, &headers)
        .await
        .unwrap_or_default();
    let client_id = server
        .resolved_oauth_client_id()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if app_url.is_empty() {
                format!("devforge-{}", catalog)
            } else {
                devforge_mcp::cimd_client_id(&app_url)
            }
        });
    let client_secret = server.oauth_client_secret_opt().map(str::to_string);

    let token_resp = devforge_mcp::exchange_code_with_secret(
        &token_endpoint,
        &client_id,
        client_secret.as_deref(),
        &redirect_uri,
        &params.code,
        &verifier,
    )
    .await
    .map_err(|e| ApiError::message(format!("Échange OAuth échoué : {}", e)))?;

    if server.oauth_token_endpoint.is_empty() {
        server.oauth_token_endpoint = token_endpoint;
    }
    if server.oauth_client_id.is_empty() {
        server.oauth_client_id = client_id;
    }

    // Calculer expiration
    let expires_at = if let Some(exp) = token_resp.expires_in {
        (Utc::now() + chrono::Duration::seconds(exp)).to_rfc3339()
    } else {
        String::new()
    };

    // Persister tokens
    server.oauth_access_token = token_resp.access_token;
    server.oauth_refresh_token = token_resp.refresh_token;
    server.oauth_expires_at = expires_at;
    server.oauth_scopes = token_resp.scope;

    state.mcp.clients.upsert(server.clone()).await;
    persist_mcp(&state, &server).await?;

    // Supprimer l'état pending
    let _ = sqlx::query("DELETE FROM mcp_oauth_pending WHERE state = $1")
        .bind(&params.state)
        .execute(&state.pool)
        .await;

    Ok(axum::response::Html(success_html().to_string()))
}

/// HTML de succès OAuth (factorisation)
fn success_html() -> &'static str {
    r#"
<!DOCTYPE html>
<html lang="fr">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>Connexion OAuth réussie</title>
    <style>
        body {
            font-family: system-ui, -apple-system, sans-serif;
            display: flex;
            align-items: center;
            justify-content: center;
            min-height: 100vh;
            margin: 0;
            background: #1c1c1e;
            color: #fff;
        }
        .card {
            background: #2a2a2e;
            border-radius: 16px;
            padding: 2rem;
            text-align: center;
            max-width: 400px;
        }
        .success {
            font-size: 4rem;
            margin-bottom: 1rem;
        }
        h1 {
            font-size: 1.5rem;
            margin: 0 0 0.5rem;
        }
        p {
            color: #a0a0a8;
            margin: 0;
        }
    </style>
    <script>
        // Fermer popup après 2s
        setTimeout(() => {
            if (window.opener) {
                window.opener.postMessage({ type: 'mcp_oauth_success' }, '*');
                window.close();
            }
        }, 2000);
    </script>
</head>
<body>
    <div class="card">
        <div class="success">✓</div>
        <h1>Connexion OAuth réussie</h1>
        <p>Tu peux fermer cette fenêtre.</p>
    </div>
</body>
</html>
    "#
}

/// Échange code OAuth → tokens avec client_secret (Slack, providers confidentiels)
async fn exchange_code_with_secret(
    token_endpoint: &str,
    client_id: &str,
    client_secret: &str,
    redirect_uri: &str,
    code: &str,
    code_verifier: &str,
) -> Result<devforge_mcp::TokenResponse, ApiError> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| ApiError::message(format!("Reqwest build: {e}")))?;

    let params = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("client_id", client_id),
        ("client_secret", client_secret),
        ("code_verifier", code_verifier),
    ];

    let res = client
        .post(token_endpoint)
        .form(&params)
        .send()
        .await
        .map_err(|e| ApiError::message(format!("Token exchange POST: {e}")))?;

    let status = res.status();
    let text = res.text().await.unwrap_or_default();

    if !status.is_success() {
        return Err(ApiError::message(format!(
            "Token exchange → HTTP {status}: {}",
            text.chars().take(300).collect::<String>()
        )));
    }

    let token: devforge_mcp::TokenResponse =
        serde_json::from_str(&text).map_err(|e| ApiError::message(format!("Token parse: {e}")))?;

    Ok(token)
}

/// Déconnecter OAuth (revoke + clear tokens)
async fn disconnect_oauth(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace_uuid(&state, &headers).await?;
    let mut server = state
        .mcp
        .clients
        .get(&id)
        .await
        .ok_or_else(|| ApiError::not_found("mcp server"))?;

    if !server.workspace_uuid.is_empty() && server.workspace_uuid != ws {
        return Err(ApiError::not_found("mcp server"));
    }

    // Clear OAuth tokens
    server.oauth_access_token.clear();
    server.oauth_refresh_token.clear();
    server.oauth_expires_at.clear();
    server.oauth_scopes.clear();

    state.mcp.clients.upsert(server.clone()).await;
    persist_mcp(&state, &server).await?;

    Ok(Json(json!({ "ok": true })))
}

/// Servir Client ID Metadata Document (CIMD / SEP-991)
/// Pour serveurs OAuth avec client_id_metadata_document_supported (ex. Turso)
async fn oauth_client_metadata(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    // Résoudre URL publique (DB settings, headers, ou APP_URL fallback)
    let app_url = resolve_public_base_url(&state, &headers).await?;

    let logo = crate::mcp_brand::logo_uri(&app_url);
    Ok(Json(devforge_mcp::cimd_document(&app_url, Some(&logo))))
}

pub(crate) async fn persist_mcp(
    state: &AppState,
    cfg: &devforge_mcp::McpServerConfig,
) -> Result<(), ApiError> {
    let now = Utc::now().to_rfc3339();
    let headers = serde_json::to_string(&cfg.headers).unwrap_or_else(|_| "{}".into());
    let meta = serde_json::to_string(&cfg.meta).unwrap_or_else(|_| "{}".into());
    let secrets = serde_json::to_string(&cfg.secrets).unwrap_or_else(|_| "{}".into());
    let args_json = serde_json::to_string(&cfg.args).unwrap_or_else(|_| "[]".into());
    let env_json = serde_json::to_string(&cfg.env).unwrap_or_else(|_| "{}".into());
    sqlx::query(
        r#"
        INSERT INTO mcp_servers (id, workspace_uuid, name, url, enabled, catalog_id, headers_json, meta_json, secrets_json, 
                                  oauth_access_token, oauth_refresh_token, oauth_expires_at, oauth_scopes,
                                  transport, oauth_client_id, oauth_client_secret, oauth_token_endpoint, oauth_registration,
                                  command, args_json, env_json, docker_image,
                                  created_at, updated_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24)
        ON CONFLICT(id) DO UPDATE SET
            workspace_uuid = excluded.workspace_uuid,
            name = excluded.name,
            url = excluded.url,
            enabled = excluded.enabled,
            catalog_id = excluded.catalog_id,
            headers_json = excluded.headers_json,
            meta_json = excluded.meta_json,
            secrets_json = excluded.secrets_json,
            oauth_access_token = excluded.oauth_access_token,
            oauth_refresh_token = excluded.oauth_refresh_token,
            oauth_expires_at = excluded.oauth_expires_at,
            oauth_scopes = excluded.oauth_scopes,
            transport = excluded.transport,
            oauth_client_id = excluded.oauth_client_id,
            oauth_client_secret = excluded.oauth_client_secret,
            oauth_token_endpoint = excluded.oauth_token_endpoint,
            oauth_registration = excluded.oauth_registration,
            command = excluded.command,
            args_json = excluded.args_json,
            env_json = excluded.env_json,
            docker_image = excluded.docker_image,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(&cfg.id)
    .bind(&cfg.workspace_uuid)
    .bind(&cfg.name)
    .bind(&cfg.url)
    .bind(if cfg.enabled { 1 } else { 0 })
    .bind(&cfg.catalog_id)
    .bind(&headers)
    .bind(&meta)
    .bind(&secrets)
    .bind(&cfg.oauth_access_token)
    .bind(&cfg.oauth_refresh_token)
    .bind(&cfg.oauth_expires_at)
    .bind(&cfg.oauth_scopes)
    .bind(if cfg.transport.trim().is_empty() { "auto" } else { cfg.transport.as_str() })
    .bind(&cfg.oauth_client_id)
    .bind(&cfg.oauth_client_secret)
    .bind(&cfg.oauth_token_endpoint)
    .bind(&cfg.oauth_registration)
    .bind(cfg.command.clone().unwrap_or_default())
    .bind(&args_json)
    .bind(&env_json)
    .bind(cfg.docker_image.clone().unwrap_or_default())
    .bind(&now)
    .bind(&now)
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;
    Ok(())
}

#[derive(Deserialize)]
struct SecretTicketBody {
    #[serde(default)]
    secrets: HashMap<String, String>,
}

async fn complete_secret_ticket(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<SecretTicketBody>,
) -> Result<Json<Value>, ApiError> {
    let (user, team) = crate::auth_routes::current_workspace(&state, &headers)
        .await
        .map_err(ApiError::from_auth)?;
    let ticket = crate::assistant_mcp_install::load_ticket(&id).map_err(ApiError::message)?;
    if ticket.workspace != team.uuid {
        return Err(ApiError::not_found("ticket"));
    }
    let result = crate::assistant_mcp_install::complete_ticket(&state, &user.uuid, &id, body.secrets)
        .await
        .map_err(ApiError::message)?;
    Ok(Json(result))
}

#[derive(sqlx::FromRow)]
struct McpDbRow {
    id: String,
    workspace_uuid: String,
    name: String,
    url: String,
    enabled: i64,
    catalog_id: Option<String>,
    headers_json: String,
    meta_json: String,
    secrets_json: String,
    oauth_access_token: String,
    oauth_refresh_token: String,
    oauth_expires_at: String,
    oauth_scopes: String,
    transport: String,
    oauth_client_id: String,
    oauth_client_secret: String,
    oauth_token_endpoint: String,
    oauth_registration: String,
    command: String,
    args_json: String,
    env_json: String,
    docker_image: String,
}

pub async fn load_mcp_from_db(state: &AppState) -> Result<(), sqlx::Error> {
    let rows: Vec<McpDbRow> = sqlx::query_as(
        "SELECT id, workspace_uuid, name, url, enabled, catalog_id, headers_json, meta_json, secrets_json, 
                COALESCE(oauth_access_token, '') as oauth_access_token,
                COALESCE(oauth_refresh_token, '') as oauth_refresh_token,
                COALESCE(oauth_expires_at, '') as oauth_expires_at,
                COALESCE(oauth_scopes, '') as oauth_scopes,
                COALESCE(transport, 'auto') as transport,
                COALESCE(oauth_client_id, '') as oauth_client_id,
                COALESCE(oauth_client_secret, '') as oauth_client_secret,
                COALESCE(oauth_token_endpoint, '') as oauth_token_endpoint,
                COALESCE(oauth_registration, '') as oauth_registration,
                COALESCE(command, '') as command,
                COALESCE(args_json, '[]') as args_json,
                COALESCE(env_json, '{}') as env_json,
                COALESCE(docker_image, '') as docker_image
         FROM mcp_servers",
    )
    .fetch_all(&state.pool)
    .await?;
    for row in rows {
        let McpDbRow {
            id,
            workspace_uuid: ws,
            name,
            url,
            enabled,
            catalog_id,
            headers_json,
            meta_json,
            secrets_json,
            oauth_access_token: oauth_access,
            oauth_refresh_token: oauth_refresh,
            oauth_expires_at: oauth_expires,
            oauth_scopes,
            transport,
            oauth_client_id,
            oauth_client_secret,
            oauth_token_endpoint,
            oauth_registration,
            command,
            args_json,
            env_json,
            docker_image,
        } = row;
        let headers: HashMap<String, String> =
            serde_json::from_str(&headers_json).unwrap_or_default();
        let meta: HashMap<String, String> = serde_json::from_str(&meta_json).unwrap_or_default();
        let secrets: HashMap<String, String> =
            serde_json::from_str(&secrets_json).unwrap_or_default();
        let args: Vec<String> = serde_json::from_str(&args_json).unwrap_or_default();
        let env: HashMap<String, String> = serde_json::from_str(&env_json).unwrap_or_default();
        state
            .mcp
            .clients
            .upsert(devforge_mcp::McpServerConfig {
                id,
                name,
                url,
                enabled: enabled != 0,
                headers,
                catalog_id,
                meta,
                secrets,
                workspace_uuid: ws,
                oauth_access_token: oauth_access,
                oauth_refresh_token: oauth_refresh,
                oauth_expires_at: oauth_expires,
                oauth_scopes,
                transport,
                oauth_client_id,
                oauth_client_secret,
                oauth_token_endpoint,
                oauth_registration,
                command: if command.trim().is_empty() {
                    None
                } else {
                    Some(command)
                },
                args,
                env,
                docker_image: if docker_image.trim().is_empty() {
                    None
                } else {
                    Some(docker_image)
                },
            })
            .await;
    }
    Ok(())
}

struct McpPgStore {
    pool: sqlx::PgPool,
}

#[async_trait::async_trait]
impl devforge_mcp::McpConfigStore for McpPgStore {
    async fn persist_server(&self, server: &devforge_mcp::McpServerConfig) {
        let now = Utc::now().to_rfc3339();
        let headers = serde_json::to_string(&server.headers).unwrap_or_else(|_| "{}".into());
        let meta = serde_json::to_string(&server.meta).unwrap_or_else(|_| "{}".into());
        let secrets = serde_json::to_string(&server.secrets).unwrap_or_else(|_| "{}".into());
        let _ = sqlx::query(
            r#"UPDATE mcp_servers SET
                oauth_access_token = $1,
                oauth_refresh_token = $2,
                oauth_expires_at = $3,
                oauth_scopes = $4,
                oauth_token_endpoint = $5,
                oauth_client_id = $6,
                oauth_client_secret = $7,
                oauth_registration = $8,
                updated_at = $9
               WHERE id = $10"#,
        )
        .bind(&server.oauth_access_token)
        .bind(&server.oauth_refresh_token)
        .bind(&server.oauth_expires_at)
        .bind(&server.oauth_scopes)
        .bind(&server.oauth_token_endpoint)
        .bind(&server.oauth_client_id)
        .bind(&server.oauth_client_secret)
        .bind(&server.oauth_registration)
        .bind(&now)
        .bind(&server.id)
        .execute(&self.pool)
        .await;
        let _ = (headers, meta, secrets);
    }
}

pub async fn bind_mcp_store(state: &AppState) {
    state
        .mcp
        .clients
        .set_store(std::sync::Arc::new(McpPgStore {
            pool: state.pool.clone(),
        }))
        .await;
}

/// Extrait org claim du JWT OAuth (décodage base64 non-vérifié, lecture seule)
fn extract_org_from_jwt(token: &str) -> Option<String> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return None;
    }

    // Décoder le payload (segment du milieu) - essayer URL_SAFE_NO_PAD puis STANDARD
    let payload_b64 = parts[1];
    let decoded = general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .or_else(|_| general_purpose::STANDARD.decode(payload_b64))
        .ok()?;

    let payload: Value = serde_json::from_slice(&decoded).ok()?;

    // Chercher org claim (différents champs possibles)
    payload
        .get("org")
        .or_else(|| payload.get("organization"))
        .or_else(|| payload.get("org_slug"))
        .and_then(|o| o.as_str())
        .map(|s| s.to_string())
}

/// Lie une base Turso via MCP tools OAuth + Platform API (préféré)
async fn link_turso_via_mcp(
    state: &AppState,
    server_id: &str,
    db_name: &str,
    hostname_hint: Option<&str>,
    org_hint: Option<&str>,
) -> Result<(String, String), String> {
    // 1. Récupérer le serveur pour avoir oauth_access_token
    let server = state
        .mcp
        .clients
        .get(server_id)
        .await
        .ok_or_else(|| "Server not found for OAuth token".to_string())?;

    let oauth_token = server.oauth_access_token.clone();
    if oauth_token.is_empty() {
        return Err("OAuth access token missing".to_string());
    }

    // 2. TOUJOURS lister pour découvrir hostname + org (même si hostname fourni)
    let list_result = state
        .mcp
        .clients
        .call_remote_tool(server_id, "list_databases", json!({}))
        .await
        .map_err(|e| format!("list_databases MCP failed: {}", e))?;

    // Extraire databases en gérant différents formats de réponse
    let databases = if let Some(dbs) = list_result.get("databases").and_then(|d| d.as_array()) {
        dbs.clone()
    } else if let Some(content) = list_result.get("content") {
        if let Some(arr) = content.as_array() {
            arr.clone()
        } else if let Some(s) = content.as_str() {
            if let Ok(parsed) = serde_json::from_str::<Value>(s) {
                if let Some(dbs) = parsed.get("databases").and_then(|d| d.as_array()) {
                    dbs.clone()
                } else if let Some(arr) = parsed.as_array() {
                    arr.clone()
                } else {
                    return Err("list_databases content parse failed".to_string());
                }
            } else {
                return Err("list_databases content not JSON".to_string());
            }
        } else {
            return Err("list_databases content invalid".to_string());
        }
    } else if let Some(arr) = list_result.as_array() {
        arr.clone()
    } else {
        return Err("list_databases response invalid".to_string());
    };

    // 3. Extraire hostname (préférer hint si fourni, sinon chercher dans list)
    let hostname = if let Some(h) = hostname_hint.filter(|h| !h.is_empty()) {
        h.to_string()
    } else {
        databases
            .iter()
            .find(|db| {
                db.get("name")
                    .or_else(|| db.get("Name"))
                    .and_then(|n| n.as_str())
                    == Some(db_name)
            })
            .and_then(|db| {
                db.get("hostname")
                    .or_else(|| db.get("Hostname"))
                    .and_then(|h| h.as_str())
                    .map(|s| s.to_string())
            })
            .ok_or_else(|| format!("DB {} not found in list_databases", db_name))?
    };

    // 4. Résoudre org avec fallbacks multiples
    let mut org = String::new();

    // Fallback 0: org_hint from frontend
    if let Some(hint) = org_hint.filter(|h| !h.is_empty()) {
        org = hint.to_string();
    }

    // Fallback 1: Top-level dans list_result
    if org.is_empty() {
        org = list_result
            .get("organization")
            .or_else(|| list_result.get("org"))
            .or_else(|| list_result.get("organizationSlug"))
            .and_then(|o| o.as_str())
            .unwrap_or("")
            .to_string();
    }

    // Fallback 2: Dans chaque objet database
    if org.is_empty() {
        org = databases
            .iter()
            .find_map(|db| {
                db.get("organization")
                    .or_else(|| db.get("org"))
                    .or_else(|| db.get("organizationSlug"))
                    .and_then(|o| o.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_default();
    }

    // Fallback 3: server.meta.org
    if org.is_empty() {
        org = server.meta.get("org").cloned().unwrap_or_default();
    }

    // Fallback 4: Décoder JWT OAuth pour extraire org claim
    if org.is_empty() {
        org = extract_org_from_jwt(&oauth_token).unwrap_or_default();
    }

    if org.is_empty() {
        return Err(
            "Organization slug missing (tried list_databases response, server.meta, JWT decode)"
                .to_string(),
        );
    }

    // 5. Persister org dans server.meta si découvert et pas déjà là
    if !org.is_empty() && server.meta.get("org").map(|s| s.as_str()) != Some(org.as_str()) {
        let mut updated_server = server.clone();
        updated_server.meta.insert("org".to_string(), org.clone());
        state.mcp.clients.upsert(updated_server.clone()).await;

        // Persister en DB
        let meta_json = serde_json::to_string(&updated_server.meta).unwrap_or_default();
        let _ = sqlx::query("UPDATE mcp_servers SET meta_json = $1 WHERE id = $2")
            .bind(&meta_json)
            .bind(server_id)
            .execute(&state.pool)
            .await;
    }

    // 3. Générer JWT via Platform REST API en utilisant OAuth token comme Bearer
    let url = format!(
        "https://api.turso.tech/v1/organizations/{}/databases/{}/auth/tokens",
        org, db_name
    );

    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(25))
        .build()
        .map_err(|e| format!("HTTP client failed: {}", e))?;

    let res = http_client
        .post(&url)
        .bearer_auth(&oauth_token)
        .json(&json!({}))
        .send()
        .await
        .map_err(|e| format!("Platform API token request failed: {}", e))?;

    let status = res.status();
    if !status.is_success() {
        let text = res.text().await.unwrap_or_default();
        return Err(format!(
            "Platform API HTTP {}: {}",
            status,
            text.chars().take(280).collect::<String>()
        ));
    }

    let response: Value = res
        .json()
        .await
        .map_err(|e| format!("Platform API response parse failed: {}", e))?;

    let jwt = response
        .get("jwt")
        .or_else(|| response.get("token"))
        .and_then(|t| t.as_str())
        .ok_or_else(|| "Platform API response missing jwt".to_string())?
        .to_string();

    Ok((hostname, jwt))
}

/// Fallback: lie une base Turso via Platform REST API (nécessite api_token + org)
async fn link_turso_via_platform_api(
    state: &AppState,
    server: &devforge_mcp::McpServerConfig,
    db_name: &str,
    body: &LinkResourceBody,
) -> Result<(String, String, String), ApiError> {
    let token = server.secrets.get("api_token")
        .ok_or_else(|| ApiError::message("Turso: Connecte-toi via OAuth (MCP → Turso → Se connecter) OU configure Platform API Token + org dans Avancé."))?;
    let org = server.meta.get("org").ok_or_else(|| {
        ApiError::message("Turso: org slug requis. Configure-le dans MCP → Turso → Avancé.")
    })?;

    let hostname = if let Some(h) = body.hostname.as_ref().filter(|h| !h.is_empty()) {
        h.clone()
    } else {
        let dbs = devforge_mcp::list_databases(token, org)
            .await
            .map_err(|e| ApiError::message(e.to_string()))?;
        dbs.into_iter()
            .find(|d| d.name == *db_name || d.db_id.as_deref() == Some(body.resource_id.as_str()))
            .map(|d| d.hostname)
            .ok_or_else(|| ApiError::message(format!("DB Turso introuvable: {db_name}")))?
    };

    let jwt = devforge_mcp::create_db_token(token, org, db_name)
        .await
        .map_err(|e| ApiError::message(e.to_string()))?;

    Ok((hostname, jwt, org.clone()))
}

#[cfg(test)]
#[path = "mcp_routes_tests.rs"]
mod access_tests;

#[cfg(test)]
mod container_logs_scope_tests {
    use super::{pick_workspace_project, route_mcp_field};
    use std::collections::HashMap;

    #[test]
    fn project_from_another_workspace_is_invisible() {
        let rows = vec![("p-other".to_string(), "ws-b".to_string())];
        assert_eq!(pick_workspace_project(&rows, "ws-a"), None);
    }

    #[test]
    fn auth_header_and_named_headers_stay_out_of_meta() {
        let mut headers = HashMap::new();
        let mut secrets = HashMap::new();
        let mut meta = HashMap::new();
        route_mcp_field(
            "auth_header",
            "Bearer secret-token",
            true,
            &mut headers,
            &mut secrets,
            &mut meta,
        );
        route_mcp_field(
            "header:X-Api-Key",
            "zima-key",
            true,
            &mut headers,
            &mut secrets,
            &mut meta,
        );
        route_mcp_field(
            "org",
            "atelier",
            false,
            &mut headers,
            &mut secrets,
            &mut meta,
        );
        route_mcp_field(
            "token",
            "ghp_should_be_secret",
            true,
            &mut headers,
            &mut secrets,
            &mut meta,
        );
        assert_eq!(
            headers.get("Authorization").map(String::as_str),
            Some("Bearer secret-token")
        );
        assert_eq!(
            headers.get("X-Api-Key").map(String::as_str),
            Some("zima-key")
        );
        assert_eq!(meta.get("org").map(String::as_str), Some("atelier"));
        assert!(secrets.contains_key("token"));
        assert!(!meta
            .values()
            .any(|v| v.contains("secret") || v.contains("zima")));
        assert!(!secrets.values().any(|v| v == "zima-key"));
    }

    #[test]
    fn own_and_legacy_projects_are_visible() {
        let rows = vec![
            ("p-other".to_string(), "ws-b".to_string()),
            ("p-mine".to_string(), "ws-a".to_string()),
        ];
        assert_eq!(
            pick_workspace_project(&rows, "ws-a").as_deref(),
            Some("p-mine")
        );
        let legacy = vec![("p-legacy".to_string(), String::new())];
        assert_eq!(
            pick_workspace_project(&legacy, "ws-a").as_deref(),
            Some("p-legacy")
        );
    }
}
