//! Project infra routes: ports, domains, proxy, wireguard, deploy lifecycle, github versions.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::state::{AppState, Project};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/projects/{uuid}/ports",
            get(list_ports).post(upsert_port),
        )
        .route(
            "/api/v1/projects/{uuid}/ports/{id}",
            axum::routing::delete(delete_port),
        )
        .route(
            "/api/v1/projects/{uuid}/domains",
            get(list_domains).post(attach_domain),
        )
        .route(
            "/api/v1/projects/{uuid}/domains/{id}",
            axum::routing::delete(detach_domain),
        )
        .route(
            "/api/v1/projects/{uuid}/domains/{id}/primary",
            post(set_primary_domain),
        )
        .route(
            "/api/v1/projects/{uuid}/domains/primary",
            post(set_primary_domain_fqdn),
        )
        .route(
            "/api/v1/projects/{uuid}/proxy/routes",
            get(list_proxy).post(upsert_proxy),
        )
        .route("/api/v1/projects/{uuid}/proxy/sync", post(sync_proxy))
        .route(
            "/api/v1/projects/{uuid}/lifecycle/{action}",
            post(lifecycle),
        )
        .route("/api/v1/projects/{uuid}/preview", get(preview_status))
        .route("/api/v1/projects/{uuid}/preview/start", post(preview_start))
        .route("/api/v1/projects/{uuid}/preview/stop", post(preview_stop))
        .route("/api/v1/projects/{uuid}/status", get(project_status))
        .route(
            "/api/v1/projects/{uuid}/runtime-logs",
            get(project_runtime_logs),
        )
        .route("/api/v1/system/proxy/status", get(proxy_status))
        .route("/api/v1/system/proxy/restart", post(proxy_restart))
        .route("/api/v1/system/proxy/ensure", post(proxy_ensure))
        .route("/api/v1/system/health", get(system_health))
        .route(
            "/api/v1/projects/{uuid}/agents",
            get(list_agents).post(create_agent),
        )
        .route(
            "/api/v1/projects/{uuid}/agents/{agent_uuid}",
            axum::routing::patch(update_agent),
        )
        .route(
            "/api/v1/projects/{uuid}/agents/{agent_uuid}/run",
            post(run_agent_now),
        )
        .route(
            "/api/v1/projects/{uuid}/agents/{agent_uuid}/enable",
            post(enable_agent),
        )
        .route(
            "/api/v1/projects/{uuid}/agents/{agent_uuid}/disable",
            post(disable_agent),
        )
        .route(
            "/api/v1/projects/{uuid}/agents/{agent_uuid}/messages",
            get(list_agent_messages).delete(clear_agent_messages),
        )
        .route(
            "/api/v1/projects/{uuid}/agents/{agent_uuid}/share",
            post(create_agent_share),
        )
        .route(
            "/api/v1/shared/agents/{token}",
            get(get_shared_agent_conversation),
        )
        .route("/api/v1/wireguard/networks", get(list_wg).post(create_wg))
        .route("/api/v1/wireguard/networks/{id}/peers", post(add_wg_peer))
        .route("/api/v1/wireguard/networks/{id}/apply", post(apply_wg))
        .route("/api/v1/storage/buckets", get(list_buckets))
        .route(
            "/api/v1/storage/buckets/{bucket}/objects",
            get(list_objects).post(put_object),
        )
        .route(
            "/api/v1/projects/{uuid}/backups",
            get(list_backups).post(create_backup),
        )
        .route(
            "/api/v1/projects/{uuid}/backups/{id}/restore-preview",
            post(restore_preview),
        )
        .route("/api/v1/github/status", get(gh_status))
        .route(
            "/api/v1/github/connect",
            post(gh_connect).delete(gh_disconnect),
        )
        .route("/api/v1/github/repos", get(gh_repos))
        .route("/api/v1/github/detect", post(gh_detect))
        .route("/api/v1/github/{owner}/{repo}/branches", get(gh_branches))
        .route("/api/v1/projects/{uuid}/detect", post(project_detect))
        .route("/api/v1/github/{owner}/{repo}/tags", get(gh_tags))
        .route("/api/v1/github/{owner}/{repo}/commits", get(gh_commits))
        .route("/api/v1/github/{owner}/{repo}/releases", get(gh_releases))
        .route("/api/v1/webhooks/github", post(github_webhook))
}

#[allow(dead_code)]
async fn fetch_project(
    state: &AppState,
    uuid: &str,
) -> Result<Project, (axum::http::StatusCode, Json<Value>)> {
    sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE uuid = $1")
        .bind(uuid)
        .fetch_optional(&state.pool)
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"ok": false, "error": e.to_string()})),
            )
        })?
        .ok_or_else(|| {
            (
                axum::http::StatusCode::NOT_FOUND,
                Json(json!({"ok": false, "error": "project not found"})),
            )
        })
}

async fn auth_project(
    state: &AppState,
    headers: &HeaderMap,
    uuid: &str,
) -> Result<Project, (axum::http::StatusCode, Json<Value>)> {
    let (_user, workspace) = crate::auth_routes::current_workspace(state, headers).await?;
    sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE uuid = $1 AND workspace_uuid = $2")
        .bind(uuid)
        .bind(&workspace.uuid)
        .fetch_optional(&state.pool)
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"ok": false, "error": e.to_string()})),
            )
        })?
        .ok_or_else(|| {
            (
                axum::http::StatusCode::NOT_FOUND,
                Json(json!({"ok": false, "error": "project not found"})),
            )
        })
}

async fn require_instance_admin(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(), (axum::http::StatusCode, Json<Value>)> {
    let (user, _) = crate::auth_routes::current_workspace(state, headers).await?;
    if user.role != "instance_admin" {
        return Err((
            axum::http::StatusCode::FORBIDDEN,
            Json(json!({"error": "Réservé à l’admin instance"})),
        ));
    }
    Ok(())
}

fn ctx(p: &Project) -> devforge_shared::ProjectTestContext {
    devforge_shared::ProjectTestContext {
        project_uuid: p.uuid.clone(),
        server_id: p.server_id.clone().unwrap_or_default(),
        workdir: p.workdir.clone().unwrap_or_default(),
        test_command: p.test_command.clone().unwrap_or_default(),
        timeout: None,
    }
}

async fn list_ports(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    Ok(Json(state.ports.list(&uuid).await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?))
}

#[derive(Deserialize)]
pub struct UpsertPortBody {
    pub container_port: u16,
    pub public_port: Option<u16>,
    pub protocol: Option<String>,
    pub public: Option<bool>,
}

async fn upsert_port(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
    Json(body): Json<UpsertPortBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    Ok(Json(
        state
            .ports
            .upsert(
                &uuid,
                body.container_port,
                body.public_port,
                body.protocol.as_deref(),
                body.public.unwrap_or(true),
            )
            .await
            .map_err(|e| {
                (
                    axum::http::StatusCode::BAD_REQUEST,
                    Json(json!({"error": e.to_string()})),
                )
            })?,
    ))
}

async fn delete_port(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((uuid, id)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    Ok(Json(state.ports.delete(&uuid, &id).await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?))
}

async fn list_domains(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let project = auth_project(&state, &headers, &uuid).await?;
    // Rehydrate domaine principal depuis production_url
    if let Some(ref url) = project.production_url {
        if let Some(fqdn) = normalize_fqdn(url) {
            let listed = state.domains.list(&uuid).await.ok();
            let missing = listed
                .as_ref()
                .and_then(|v| v.get("domains").and_then(|d| d.as_array()))
                .map(|arr| {
                    !arr.iter().any(|d| {
                        d.get("fqdn")
                            .and_then(|f| f.as_str())
                            .map(|f| f.eq_ignore_ascii_case(&fqdn))
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(true);
            if missing {
                let _ = state.domains.attach(&uuid, &fqdn, true).await;
            }
            crate::routes::ensure_all_domain_proxy_routes(
                &state,
                &uuid,
                &fqdn,
                project.port.clamp(1, 65535) as u16,
            )
            .await;
        }
    }

    let mut payload = state.domains.list(&uuid).await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;

    let primary_fqdn = project.production_url.as_deref().and_then(normalize_fqdn);
    if let Some(arr) = payload.get_mut("domains").and_then(|d| d.as_array_mut()) {
        for d in arr.iter_mut() {
            let is_primary = d
                .get("fqdn")
                .and_then(|f| f.as_str())
                .zip(primary_fqdn.as_deref())
                .map(|(f, p)| f.eq_ignore_ascii_case(p))
                .unwrap_or(false);
            if let Some(obj) = d.as_object_mut() {
                obj.insert("is_primary".into(), json!(is_primary));
            }
        }
        // Domaine principal en premier
        arr.sort_by_key(|d| {
            !d.get("is_primary")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        });
    }
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("primary_fqdn".into(), json!(primary_fqdn));
        obj.insert(
            "production_url".into(),
            json!(project.production_url.clone()),
        );
    }
    Ok(Json(payload))
}

fn normalize_fqdn(raw: &str) -> Option<String> {
    let host = raw
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches('.')
        .to_lowercase();
    if host.is_empty() || !host.contains('.') {
        None
    } else {
        Some(host)
    }
}

async fn refresh_oidc_after_domain_change(state: &AppState, project_uuid: &str) {
    if let Err(e) =
        crate::project_oidc::refresh_dedicated_client_callbacks(&state.pool, project_uuid).await
    {
        tracing::warn!(
            project = %project_uuid,
            error = %e,
            "sync callbacks OIDC après changement de domaine"
        );
    }
}

async fn apply_primary_fqdn(
    state: &AppState,
    project: &Project,
    fqdn_raw: &str,
) -> Result<String, (axum::http::StatusCode, Json<Value>)> {
    let fqdn = normalize_fqdn(fqdn_raw).ok_or_else(|| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": "fqdn invalide"})),
        )
    })?;
    let url = format!("https://{fqdn}");
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query("UPDATE projects SET production_url = $1, updated_at = $2 WHERE uuid = $3")
        .bind(&url)
        .bind(&now)
        .bind(&project.uuid)
        .execute(&state.pool)
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    crate::routes::ensure_project_primary_domain(
        state,
        &project.uuid,
        &url,
        project.port.clamp(1, 65535) as u16,
    )
    .await
    .map_err(|e| (e.status, Json(json!({"error": e.message}))))?;
    Ok(fqdn)
}

#[derive(Deserialize)]
pub struct AttachDomainBody {
    pub fqdn: String,
    pub tls: Option<bool>,
    /// Défaut true : un domaine ajouté manuellement devient le principal.
    pub primary: Option<bool>,
}

async fn attach_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
    Json(body): Json<AttachDomainBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let project = auth_project(&state, &headers, &uuid).await?;
    let as_primary = body.primary.unwrap_or(true);
    let mut out = state
        .domains
        .attach(&uuid, &body.fqdn, body.tls.unwrap_or(true))
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({"error": e.to_string()})),
            )
        })?;

    if as_primary {
        let fqdn = apply_primary_fqdn(&state, &project, &body.fqdn).await?;
        if let Some(obj) = out.as_object_mut() {
            obj.insert("primary".into(), json!(true));
            obj.insert("primary_fqdn".into(), json!(fqdn));
        }
    } else if let Some(fqdn) = normalize_fqdn(&body.fqdn) {
        // Alias : sync toutes les routes (primary inchangé + nouvel host)
        let primary = project
            .production_url
            .as_deref()
            .and_then(normalize_fqdn)
            .unwrap_or_else(|| fqdn.clone());
        crate::routes::ensure_all_domain_proxy_routes(
            &state,
            &uuid,
            &primary,
            project.port.clamp(1, 65535) as u16,
        )
        .await;
        crate::sso::sync_project_proxy(&state, &project).await;
    }
    crate::dns::sync_project(&state, &uuid).await;
    refresh_oidc_after_domain_change(&state, &uuid).await;
    Ok(Json(out))
}

async fn detach_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((uuid, id)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let project = auth_project(&state, &headers, &uuid).await?;
    let listed = state.domains.list(&uuid).await.ok();
    let detached_fqdn = listed
        .as_ref()
        .and_then(|v| v.get("domains").and_then(|d| d.as_array()))
        .and_then(|arr| {
            arr.iter()
                .find(|d| d.get("id").and_then(|i| i.as_str()) == Some(id.as_str()))
        })
        .and_then(|d| {
            d.get("fqdn")
                .and_then(|f| f.as_str())
                .map(|s| s.to_string())
        });

    let out = state.domains.detach(&uuid, &id).await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;

    // Si on retire le principal, basculer vers un autre domaine restant (sinon clear).
    let primary = project.production_url.as_deref().and_then(normalize_fqdn);
    if primary
        .as_ref()
        .zip(detached_fqdn.as_ref())
        .is_some_and(|(p, d)| p.eq_ignore_ascii_case(d))
    {
        let remaining = state.domains.list(&uuid).await.ok().and_then(|v| {
            v.get("domains").and_then(|d| d.as_array()).and_then(|arr| {
                arr.iter()
                    .filter_map(|d| {
                        d.get("fqdn")
                            .and_then(|f| f.as_str())
                            .map(|s| s.to_string())
                    })
                    .next()
            })
        });
        if let Some(next) = remaining {
            let _ = apply_primary_fqdn(&state, &project, &next).await;
        } else {
            let now = chrono::Utc::now().to_rfc3339();
            let _ = sqlx::query(
                "UPDATE projects SET production_url = NULL, updated_at = $1 WHERE uuid = $2",
            )
            .bind(&now)
            .bind(&uuid)
            .execute(&state.pool)
            .await;
            // Plus de domaines : retirer toutes les routes proxy orphelines
            crate::routes::ensure_all_domain_proxy_routes(
                &state,
                &uuid,
                "",
                project.port.clamp(1, 65535) as u16,
            )
            .await;
            crate::sso::sync_project_proxy(&state, &project).await;
        }
    } else if let Some(ref kept_primary) = primary {
        // Alias retiré : resync les routes restantes (primary + autres alias)
        crate::routes::ensure_all_domain_proxy_routes(
            &state,
            &uuid,
            kept_primary,
            project.port.clamp(1, 65535) as u16,
        )
        .await;
        crate::sso::sync_project_proxy(&state, &project).await;
    }
    if let Some(ref fqdn) = detached_fqdn {
        crate::dns::remove_fqdn(&state, fqdn).await;
    }
    refresh_oidc_after_domain_change(&state, &uuid).await;
    Ok(Json(out))
}

async fn set_primary_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((uuid, id)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let project = auth_project(&state, &headers, &uuid).await?;
    let listed = state.domains.list(&uuid).await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    let fqdn = listed
        .get("domains")
        .and_then(|d| d.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|d| d.get("id").and_then(|i| i.as_str()) == Some(id.as_str()))
        })
        .and_then(|d| d.get("fqdn").and_then(|f| f.as_str()))
        .ok_or_else(|| {
            (
                axum::http::StatusCode::NOT_FOUND,
                Json(json!({"error": "domaine introuvable"})),
            )
        })?;
    let primary_fqdn = apply_primary_fqdn(&state, &project, fqdn).await?;
    refresh_oidc_after_domain_change(&state, &uuid).await;
    Ok(Json(json!({
        "ok": true,
        "primary_fqdn": primary_fqdn,
        "production_url": format!("https://{primary_fqdn}"),
    })))
}

#[derive(Deserialize)]
pub struct PrimaryFqdnBody {
    pub fqdn: String,
}

async fn set_primary_domain_fqdn(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
    Json(body): Json<PrimaryFqdnBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let project = auth_project(&state, &headers, &uuid).await?;
    let primary_fqdn = apply_primary_fqdn(&state, &project, &body.fqdn).await?;
    refresh_oidc_after_domain_change(&state, &uuid).await;
    Ok(Json(json!({
        "ok": true,
        "primary_fqdn": primary_fqdn,
        "production_url": format!("https://{primary_fqdn}"),
    })))
}

async fn list_proxy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    Ok(Json(state.proxy.list(&uuid).await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?))
}

#[derive(Deserialize)]
pub struct ProxyBody {
    pub host: String,
    pub path_prefix: Option<String>,
    pub target_port: u16,
    pub https_redirect: Option<bool>,
}

async fn upsert_proxy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
    Json(body): Json<ProxyBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    Ok(Json(
        state
            .proxy
            .upsert(devforge_proxy::ProxyRoute {
                id: String::new(),
                project_uuid: uuid,
                host: body.host,
                path_prefix: body.path_prefix.unwrap_or_else(|| "/".into()),
                target_port: body.target_port,
                https_redirect: body.https_redirect.unwrap_or(true),
            })
            .await
            .map_err(|e| {
                (
                    axum::http::StatusCode::BAD_REQUEST,
                    Json(json!({"error": e.to_string()})),
                )
            })?,
    ))
}

async fn sync_proxy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let project = auth_project(&state, &headers, &uuid).await?;
    let settings = crate::sso::load_sso_settings(&state.pool).await;
    let addr = if crate::sso::should_protect_project(&settings, &project) {
        settings.effective_forward_auth_address()
    } else {
        None
    };
    Ok(Json(
        state
            .proxy
            .sync_with(&uuid, addr.as_deref())
            .await
            .map_err(|e| {
                (
                    axum::http::StatusCode::BAD_REQUEST,
                    Json(json!({"error": e.to_string()})),
                )
            })?,
    ))
}

async fn preview_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    let result = state
        .registry
        .execute("local_preview_status", json!({ "project_uuid": uuid }))
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    Ok(Json(json!({ "data": result })))
}

#[derive(Deserialize, Default)]
struct PreviewStartBody {
    force: Option<bool>,
}

async fn preview_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
    body: Option<Json<PreviewStartBody>>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    let force = body.and_then(|Json(b)| b.force).unwrap_or(false);
    let result = state
        .registry
        .execute(
            "start_local_preview",
            json!({ "project_uuid": uuid, "force": force }),
        )
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    Ok(Json(json!({ "data": result })))
}

async fn preview_stop(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    let result = state
        .registry
        .execute("stop_local_preview", json!({ "project_uuid": uuid }))
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    Ok(Json(json!({ "data": result })))
}

async fn lifecycle(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((uuid, action)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let project = auth_project(&state, &headers, &uuid).await?;
    let c = ctx(&project);
    // P2 : reçu pour les actions confirmées (arrêter, redémarrer, reconstruire).
    let receipt = if matches!(action.as_str(), "build" | "stop" | "restart") {
        match crate::auth_routes::current_workspace(&state, &headers).await {
            Ok((user, _)) => {
                crate::receipts::begin_for_user(
                    &state.pool,
                    &headers,
                    &user,
                    &project,
                    &action,
                    None,
                    None,
                )
                .await
            }
            Err(_) => None,
        }
    } else {
        None
    };
    let out = match action.as_str() {
        "build" => state.deploy.build(&c, None).await,
        "start" => state.deploy.start(&c).await,
        "stop" => state.deploy.stop(&c).await,
        "restart" => state.deploy.restart(&c).await,
        _ => {
            return Err((
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({"ok": false, "error": "action must be build|start|stop|restart"})),
            ))
        }
    };
    let ok = out.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    let err = out
        .get("error")
        .and_then(|v| v.as_str())
        .map(|e| e.chars().take(400).collect::<String>());
    crate::receipts::finish(&state.pool, receipt.as_ref(), ok, err.as_deref()).await;
    if ok {
        let next = match action.as_str() {
            "stop" => Some("stopped"),
            "start" | "restart" => Some("live"),
            _ => None,
        };
        if let Some(st) = next {
            let _ = sqlx::query("UPDATE projects SET status = $1, updated_at = $2 WHERE uuid = $3")
                .bind(st)
                .bind(chrono::Utc::now().to_rfc3339())
                .bind(&uuid)
                .execute(&state.pool)
                .await;
        }
    }
    Ok(Json(json!({"data": out})))
}

async fn project_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let project = auth_project(&state, &headers, &uuid).await?;
    let status = state.deploy.status(&ctx(&project)).await;
    Ok(Json(json!({"data": status})))
}

#[derive(Debug, Deserialize, Default)]
struct RuntimeLogsQuery {
    tail: Option<u64>,
    /// Durée (`30m`, `2h`, `1h30m`, `1d`), RFC 3339 ou epoch.
    since: Option<String>,
    /// Filtre texte insensible à la casse.
    grep: Option<String>,
    /// `error` | `warn` | `info` | `debug` | `all`.
    level: Option<String>,
    /// Horodatage Docker en tête de ligne (défaut : oui).
    timestamps: Option<bool>,
    /// Service annexe (conteneur `<app>-<service>`).
    service: Option<String>,
    /// Taille max de la sortie en octets (défaut 256 Kio, max 400 Kio).
    max_bytes: Option<u64>,
}

/// Logs d’exécution du conteneur (lecture seule, secrets masqués) : app Android (bouton Logs),
/// agents et outil MCP `get_container_logs`.
async fn project_runtime_logs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
    axum::extract::Query(q): axum::extract::Query<RuntimeLogsQuery>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let project = auth_project(&state, &headers, &uuid).await?;
    let opts = devforge_deploy::runtime_logs::RuntimeLogsOptions::from_params(
        &devforge_deploy::runtime_logs::RuntimeLogsParams {
            tail: q.tail,
            since: q.since.as_deref(),
            grep: q.grep.as_deref(),
            level: q.level.as_deref(),
            timestamps: q.timestamps,
            service: q.service.as_deref(),
            max_bytes: q.max_bytes,
        },
    )
    .map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e})),
        )
    })?;
    let out = state.deploy.runtime_logs_with(&ctx(&project), &opts).await;
    Ok(Json(json!({"data": out})))
}

#[derive(Debug, serde::Serialize, sqlx::FromRow)]
struct AgentRow {
    uuid: String,
    project_uuid: String,
    name: String,
    role: String,
    kind: String,
    parent_agent_uuid: Option<String>,
    status: String,
    enabled: i64,
    trigger_type: String,
    trigger_config: String,
    instructions: String,
    last_run_at: String,
    next_run_at: String,
    updated_at: String,
}

const AGENT_SELECT: &str = r#"SELECT uuid, project_uuid, name, role, kind, parent_agent_uuid, status,
       COALESCE(enabled, 1) AS enabled,
       COALESCE(trigger_type, '') AS trigger_type,
       COALESCE(trigger_config, '{}') AS trigger_config,
       COALESCE(instructions, '') AS instructions,
       COALESCE(last_run_at, '') AS last_run_at,
       COALESCE(next_run_at, '') AS next_run_at,
       updated_at
FROM project_agents"#;

async fn list_agents(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    crate::db::seed_required_agents(&state.pool, &uuid)
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    let rows = sqlx::query_as::<_, AgentRow>(&format!(
        "{AGENT_SELECT} WHERE project_uuid = $1
           ORDER BY CASE WHEN role = 'coordinator' THEN 0 ELSE 1 END,
                    updated_at DESC, name"
    ))
    .bind(&uuid)
    .fetch_all(&state.pool)
    .await
    .map_err(|e| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    Ok(Json(json!({"data": rows})))
}

#[derive(Deserialize)]
pub struct CreateAgentBody {
    pub name: String,
    pub role: Option<String>,
    pub kind: Option<String>,
    pub parent_agent_uuid: Option<String>,
    /// cron | event | system | ""
    pub trigger_type: Option<String>,
    /// JSON : { "cron_expression", "timezone", "event" }
    pub trigger_config: Option<serde_json::Value>,
    pub instructions: Option<String>,
    pub enabled: Option<bool>,
}

async fn create_agent(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
    Json(body): Json<CreateAgentBody>,
) -> Result<(axum::http::StatusCode, Json<Value>), (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    let kind = body.kind.unwrap_or_else(|| "custom".into());
    if kind == "required" {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": "kind=required est réservé au système"})),
        ));
    }
    if kind == "subagent"
        && body
            .parent_agent_uuid
            .as_ref()
            .map(|s| s.is_empty())
            .unwrap_or(true)
    {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": "subagent nécessite parent_agent_uuid"})),
        ));
    }
    let agent_uuid = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    let role = body.role.unwrap_or_else(|| "custom".into());
    let trigger_type = body
        .trigger_type
        .unwrap_or_else(|| "".into())
        .trim()
        .to_lowercase();
    if !trigger_type.is_empty() && !matches!(trigger_type.as_str(), "cron" | "event" | "system") {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": "trigger_type doit être cron, event ou system"})),
        ));
    }
    let trigger_config = body.trigger_config.unwrap_or_else(|| json!({})).to_string();
    let instructions = body
        .instructions
        .unwrap_or_default()
        .chars()
        .take(8000)
        .collect::<String>();
    let enabled: i64 = if body.enabled.unwrap_or(true) { 1 } else { 0 };
    let next_run_at = if trigger_type == "cron" {
        trigger_config_next_run(&trigger_config).unwrap_or_default()
    } else {
        String::new()
    };
    if trigger_type == "cron" {
        if let Err(e) = validate_agent_cron_config(&trigger_config) {
            return Err((
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({"ok": false, "error": e})),
            ));
        }
    }
    sqlx::query(
        r#"INSERT INTO project_agents (
            uuid, project_uuid, name, role, kind, parent_agent_uuid, status,
            enabled, trigger_type, trigger_config, instructions, last_run_at, next_run_at,
            created_at, updated_at
        ) VALUES ($1, $2, $3, $4, $5, $6, 'idle', $7, $8, $9, $10, '', $11, $12, $13)"#,
    )
    .bind(&agent_uuid)
    .bind(&uuid)
    .bind(&body.name)
    .bind(&role)
    .bind(&kind)
    .bind(&body.parent_agent_uuid)
    .bind(enabled)
    .bind(&trigger_type)
    .bind(&trigger_config)
    .bind(&instructions)
    .bind(&next_run_at)
    .bind(&now)
    .bind(&now)
    .execute(&state.pool)
    .await
    .map_err(|e| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    let row = sqlx::query_as::<_, AgentRow>(&format!("{AGENT_SELECT} WHERE uuid = $1"))
        .bind(&agent_uuid)
        .fetch_one(&state.pool)
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    Ok((axum::http::StatusCode::CREATED, Json(json!({"data": row}))))
}

#[derive(Debug, serde::Deserialize)]
pub struct UpdateAgentBody {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub trigger_type: Option<String>,
    pub trigger_config: Option<serde_json::Value>,
    pub instructions: Option<String>,
}

fn validate_agent_cron_config(config_json: &str) -> Result<(), String> {
    let v: serde_json::Value = serde_json::from_str(config_json)
        .map_err(|_| "trigger_config JSON invalide".to_string())?;
    let expr = v
        .get("cron_expression")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim();
    if expr.is_empty() {
        return Err("cron_expression requis pour un trigger cron".into());
    }
    devforge_cron::validate_cron_expression(expr)
}

fn trigger_config_next_run(config_json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(config_json).ok()?;
    let expr = v.get("cron_expression")?.as_str()?;
    let tz = v.get("timezone").and_then(|x| x.as_str());
    devforge_cron::next_run_time(expr, tz).map(|dt| dt.to_rfc3339())
}

async fn fetch_agent_row(
    pool: &sqlx::PgPool,
    agent_uuid: &str,
) -> Result<AgentRow, (axum::http::StatusCode, Json<Value>)> {
    sqlx::query_as::<_, AgentRow>(&format!("{AGENT_SELECT} WHERE uuid = $1"))
        .bind(agent_uuid)
        .fetch_one(pool)
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })
}

async fn update_agent(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((uuid, agent_uuid)): Path<(String, String)>,
    Json(body): Json<UpdateAgentBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    let existing = sqlx::query_as::<_, AgentRow>(&format!(
        "{AGENT_SELECT} WHERE uuid = $1 AND project_uuid = $2"
    ))
    .bind(&agent_uuid)
    .bind(&uuid)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?
    .ok_or_else(|| {
        (
            axum::http::StatusCode::NOT_FOUND,
            Json(json!({"ok": false, "error": "agent introuvable"})),
        )
    })?;

    let name = match body.name {
        Some(n) => {
            let t = n.trim();
            if t.is_empty() {
                return Err((
                    axum::http::StatusCode::BAD_REQUEST,
                    Json(json!({"ok": false, "error": "name requis"})),
                ));
            }
            t.chars().take(80).collect::<String>()
        }
        None => existing.name.clone(),
    };
    let enabled: i64 = body
        .enabled
        .map(|b| if b { 1 } else { 0 })
        .unwrap_or(existing.enabled);
    let trigger_type = body
        .trigger_type
        .map(|t| t.trim().to_lowercase())
        .unwrap_or_else(|| existing.trigger_type.clone());
    if !trigger_type.is_empty() && !matches!(trigger_type.as_str(), "cron" | "event" | "system") {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": "trigger_type doit être cron, event ou system"})),
        ));
    }
    let trigger_config = body
        .trigger_config
        .map(|v| v.to_string())
        .unwrap_or_else(|| existing.trigger_config.clone());
    if trigger_type == "cron" {
        if let Err(e) = validate_agent_cron_config(&trigger_config) {
            return Err((
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({"ok": false, "error": e})),
            ));
        }
    }
    let instructions = body
        .instructions
        .map(|s| s.chars().take(8000).collect::<String>())
        .unwrap_or_else(|| existing.instructions.clone());
    let next_run_at = if trigger_type == "cron" {
        trigger_config_next_run(&trigger_config).unwrap_or_default()
    } else {
        String::new()
    };
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query(
        r#"UPDATE project_agents SET
            name = $1, enabled = $2, trigger_type = $3, trigger_config = $4,
            instructions = $5, next_run_at = $6, updated_at = $7
           WHERE uuid = $8 AND project_uuid = $9"#,
    )
    .bind(&name)
    .bind(enabled)
    .bind(&trigger_type)
    .bind(&trigger_config)
    .bind(&instructions)
    .bind(&next_run_at)
    .bind(&now)
    .bind(&agent_uuid)
    .bind(&uuid)
    .execute(&state.pool)
    .await
    .map_err(|e| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    let row = fetch_agent_row(&state.pool, &agent_uuid).await?;
    Ok(Json(json!({"data": row})))
}

async fn set_agent_enabled(
    state: &AppState,
    headers: &HeaderMap,
    uuid: &str,
    agent_uuid: &str,
    enabled: bool,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(state, headers, uuid).await?;
    let now = chrono::Utc::now().to_rfc3339();
    let res = sqlx::query(
        "UPDATE project_agents SET enabled = $1, updated_at = $2 WHERE uuid = $3 AND project_uuid = $4",
    )
    .bind(if enabled { 1i64 } else { 0i64 })
    .bind(&now)
    .bind(agent_uuid)
    .bind(uuid)
    .execute(&state.pool)
    .await
    .map_err(|e| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    if res.rows_affected() == 0 {
        return Err((
            axum::http::StatusCode::NOT_FOUND,
            Json(json!({"ok": false, "error": "agent introuvable"})),
        ));
    }
    let row = fetch_agent_row(&state.pool, agent_uuid).await?;
    Ok(Json(json!({"data": row})))
}

async fn enable_agent(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((uuid, agent_uuid)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    set_agent_enabled(&state, &headers, &uuid, &agent_uuid, true).await
}

async fn disable_agent(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((uuid, agent_uuid)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    set_agent_enabled(&state, &headers, &uuid, &agent_uuid, false).await
}

async fn run_agent_now(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((uuid, agent_uuid)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    let row = sqlx::query_as::<_, AgentRow>(&format!(
        "{AGENT_SELECT} WHERE uuid = $1 AND project_uuid = $2"
    ))
    .bind(&agent_uuid)
    .bind(&uuid)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?
    .ok_or_else(|| {
        (
            axum::http::StatusCode::NOT_FOUND,
            Json(json!({"ok": false, "error": "agent introuvable"})),
        )
    })?;
    if row.enabled == 0 {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": "agent désactivé"})),
        ));
    }
    crate::routes::wake_project_agent(
        &state,
        &uuid,
        &agent_uuid,
        "AGENT-WAKE:MANUAL",
        if row.instructions.trim().is_empty() {
            "Lancement manuel demandé depuis l’onglet Agents. Exécute ta mission pour ce projet."
        } else {
            row.instructions.as_str()
        },
    )
    .await
    .map_err(|e| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"ok": false, "error": e})),
        )
    })?;
    let row = fetch_agent_row(&state.pool, &agent_uuid).await?;
    Ok(Json(json!({"ok": true, "data": row})))
}

fn serialize_redacted_json_str<S: serde::Serializer>(
    raw: &str,
    ser: S,
) -> std::result::Result<S::Ok, S::Error> {
    ser.serialize_str(&devforge_shared::redact::redact_json_str(raw))
}

#[derive(sqlx::FromRow, serde::Serialize)]
struct AgentMessageRow {
    uuid: String,
    project_uuid: String,
    agent_uuid: String,
    role: String,
    content: String,
    /// Stored tool results may predate redaction: masked on the way out.
    #[serde(serialize_with = "serialize_redacted_json_str")]
    tool_calls_json: String,
    provider: String,
    created_at: String,
    /// P5 : pièces jointes (JSON), message cité, réactions agrégées (JSON).
    attachments_json: String,
    reply_to_uuid: Option<String>,
    reactions_json: String,
}

async fn list_agent_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((uuid, agent_uuid)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    let (user, _) = crate::auth_routes::current_workspace(&state, &headers).await?;
    let sql = format!(
        r#"SELECT m.uuid, m.project_uuid, m.agent_uuid, m.role, m.content, m.tool_calls_json, m.provider, m.created_at,
                  {}
           FROM agent_messages m WHERE m.project_uuid = $1 AND m.agent_uuid = $2
           ORDER BY m.id ASC LIMIT 200"#,
        crate::rich_chat::MESSAGE_EXTRA_COLUMNS
    );
    let rows = sqlx::query_as::<_, AgentMessageRow>(&sql)
        .bind(&uuid)
        .bind(&agent_uuid)
        .bind(&user.uuid)
        .fetch_all(&state.pool)
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    Ok(Json(json!({"data": rows})))
}

async fn clear_agent_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((uuid, agent_uuid)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    sqlx::query("DELETE FROM agent_messages WHERE project_uuid = $1 AND agent_uuid = $2")
        .bind(&uuid)
        .bind(&agent_uuid)
        .execute(&state.pool)
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    Ok(Json(json!({"ok": true})))
}

async fn create_agent_share(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((uuid, agent_uuid)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    let exists: Option<(String,)> =
        sqlx::query_as("SELECT uuid FROM project_agents WHERE uuid = $1 AND project_uuid = $2")
            .bind(&agent_uuid)
            .bind(&uuid)
            .fetch_optional(&state.pool)
            .await
            .map_err(|e| {
                (
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": e.to_string()})),
                )
            })?;
    if exists.is_none() {
        return Err((
            axum::http::StatusCode::NOT_FOUND,
            Json(json!({"error": "Agent introuvable"})),
        ));
    }

    let token = uuid::Uuid::new_v4().simple().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    let expires = (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339();
    sqlx::query(
        r#"INSERT INTO agent_conversation_shares (token, project_uuid, agent_uuid, created_at, expires_at)
           VALUES ($1, $2, $3, $4, $5)"#,
    )
    .bind(&token)
    .bind(&uuid)
    .bind(&agent_uuid)
    .bind(&now)
    .bind(&expires)
    .execute(&state.pool)
    .await
    .map_err(|e| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;

    let instance_url: String =
        sqlx::query_scalar("SELECT instance_url FROM instance_settings WHERE id = 1")
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
    let base = instance_url.trim().trim_end_matches('/');
    let path = format!("/share/agent?token={token}");
    let url = if base.is_empty() {
        path.clone()
    } else {
        format!("{base}{path}")
    };

    Ok(Json(json!({
        "ok": true,
        "token": token,
        "path": path,
        "url": url,
        "expires_at": expires,
    })))
}

async fn get_shared_agent_conversation(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let token = token.trim();
    if token.is_empty() {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": "token requis"})),
        ));
    }

    let share: Option<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT project_uuid, agent_uuid, expires_at FROM agent_conversation_shares WHERE token = $1",
    )
    .bind(token)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;

    let Some((project_uuid, agent_uuid, expires_at)) = share else {
        return Err((
            axum::http::StatusCode::NOT_FOUND,
            Json(json!({"error": "Lien de partage introuvable ou expiré"})),
        ));
    };

    if let Some(exp) = expires_at.as_deref() {
        if let Ok(exp_t) = chrono::DateTime::parse_from_rfc3339(exp) {
            if exp_t < chrono::Utc::now() {
                return Err((
                    axum::http::StatusCode::GONE,
                    Json(json!({"error": "Lien de partage expiré"})),
                ));
            }
        }
    }

    let agent: Option<(String, String, String)> = sqlx::query_as(
        "SELECT name, role, status FROM project_agents WHERE uuid = $1 AND project_uuid = $2",
    )
    .bind(&agent_uuid)
    .bind(&project_uuid)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;

    let project_name: Option<String> =
        sqlx::query_scalar("SELECT name FROM projects WHERE uuid = $1")
            .bind(&project_uuid)
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten();

    let sql = format!(
        r#"SELECT m.uuid, m.project_uuid, m.agent_uuid, m.role, m.content, m.tool_calls_json, m.provider, m.created_at,
                  {}
           FROM agent_messages m WHERE m.project_uuid = $1 AND m.agent_uuid = $2
           ORDER BY m.id ASC LIMIT 500"#,
        crate::rich_chat::MESSAGE_EXTRA_COLUMNS
    );
    let rows = sqlx::query_as::<_, AgentMessageRow>(&sql)
        .bind(&project_uuid)
        .bind(&agent_uuid)
        .bind("")
        .fetch_all(&state.pool)
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;

    let (agent_name, agent_role, agent_status) =
        agent.unwrap_or_else(|| ("Conversation".into(), "custom".into(), "idle".into()));

    Ok(Json(json!({
        "ok": true,
        "data": {
            "project_uuid": project_uuid,
            "project_name": project_name,
            "agent_uuid": agent_uuid,
            "agent_name": agent_name,
            "agent_role": agent_role,
            "agent_status": agent_status,
            "expires_at": expires_at,
            "messages": rows,
        }
    })))
}

async fn list_wg(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    require_instance_admin(&state, &headers).await?;
    Ok(Json(state.wireguard.list().await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?))
}

#[derive(Deserialize)]
pub struct CreateWgBody {
    pub name: String,
    pub subnet: Option<String>,
    pub listen_port: Option<u16>,
}

async fn create_wg(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateWgBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    require_instance_admin(&state, &headers).await?;
    Ok(Json(
        state
            .wireguard
            .create(&body.name, body.subnet.as_deref(), body.listen_port)
            .await
            .map_err(|e| {
                (
                    axum::http::StatusCode::BAD_REQUEST,
                    Json(json!({"error": e.to_string()})),
                )
            })?,
    ))
}

#[derive(Deserialize)]
pub struct AddPeerBody {
    pub name: String,
    pub public_key: String,
    pub allowed_ips: String,
    pub endpoint: Option<String>,
}

async fn add_wg_peer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<AddPeerBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    require_instance_admin(&state, &headers).await?;
    Ok(Json(
        state
            .wireguard
            .add_peer(
                &id,
                &body.name,
                &body.public_key,
                &body.allowed_ips,
                body.endpoint,
            )
            .await
            .map_err(|e| {
                (
                    axum::http::StatusCode::BAD_REQUEST,
                    Json(json!({"error": e.to_string()})),
                )
            })?,
    ))
}

async fn apply_wg(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    require_instance_admin(&state, &headers).await?;
    Ok(Json(state.wireguard.apply(&id).await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?))
}

async fn list_buckets(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    require_instance_admin(&state, &headers).await?;
    Ok(Json(state.storage.list_buckets().await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?))
}

async fn list_objects(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(bucket): Path<String>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    require_instance_admin(&state, &headers).await?;
    Ok(Json(
        state
            .storage
            .list_objects(&bucket, None)
            .await
            .map_err(|e| {
                (
                    axum::http::StatusCode::BAD_REQUEST,
                    Json(json!({"error": e.to_string()})),
                )
            })?,
    ))
}

#[derive(Deserialize)]
pub struct PutObjectBody {
    pub key: String,
    pub size_bytes: Option<u64>,
    pub content_type: Option<String>,
}

async fn put_object(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(bucket): Path<String>,
    Json(body): Json<PutObjectBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    require_instance_admin(&state, &headers).await?;
    Ok(Json(
        state
            .storage
            .put(
                &bucket,
                &body.key,
                body.size_bytes,
                body.content_type.as_deref(),
            )
            .await
            .map_err(|e| {
                (
                    axum::http::StatusCode::BAD_REQUEST,
                    Json(json!({"error": e.to_string()})),
                )
            })?,
    ))
}

async fn list_backups(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    Ok(Json(state.backup.list(&uuid).await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?))
}

#[derive(Deserialize)]
pub struct CreateBackupBody {
    pub kind: Option<String>,
}

async fn create_backup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
    Json(body): Json<CreateBackupBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    Ok(Json(
        state
            .backup
            .create(&uuid, body.kind.as_deref())
            .await
            .map_err(|e| {
                (
                    axum::http::StatusCode::BAD_REQUEST,
                    Json(json!({"error": e.to_string()})),
                )
            })?,
    ))
}

async fn restore_preview(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((uuid, id)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let _ = auth_project(&state, &headers, &uuid).await?;
    Ok(Json(
        state
            .backup
            .restore_preview(&uuid, &id)
            .await
            .map_err(|e| {
                (
                    axum::http::StatusCode::BAD_REQUEST,
                    Json(json!({"error": e.to_string()})),
                )
            })?,
    ))
}

async fn gh_tags(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let (user, _) = crate::auth_routes::current_workspace(&state, &headers).await?;
    let gh = AppState::github_from_token(
        &crate::user_prefs::github_token(&state.pool, &user.uuid).await,
    );
    let tags = gh.list_tags(&owner, &repo).await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    Ok(Json(json!({"data": tags})))
}

async fn caller_github(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<std::sync::Arc<devforge_github::GitHubFacade>, (axum::http::StatusCode, Json<Value>)> {
    let (user, _) = crate::auth_routes::current_workspace(state, headers).await?;
    let token = crate::user_prefs::github_token(&state.pool, &user.uuid).await;
    Ok(AppState::github_from_token(&token))
}

async fn gh_commits(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let gh = caller_github(&state, &headers).await?;
    let commits = gh.list_commits(&owner, &repo, None).await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    Ok(Json(json!({"data": commits})))
}

async fn gh_releases(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let gh = caller_github(&state, &headers).await?;
    let releases = gh.list_releases(&owner, &repo).await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    Ok(Json(json!({"data": releases})))
}

async fn gh_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let (caller, _ws) = crate::auth_routes::current_workspace(&state, &headers).await?;
    let token = crate::user_prefs::github_token(&state.pool, &caller.uuid).await;
    let gh = AppState::github_from_token(&token);
    let connected = gh.mode() == "http";
    let mut user = Value::Null;
    if connected {
        if let Ok(u) = gh.current_user().await {
            user = json!({
                "login": u.login,
                "name": u.name,
                "html_url": u.html_url,
                "avatar_url": u.avatar_url,
            });
        }
    }
    Ok(Json(json!({
        "ok": true,
        "connected": connected,
        "mode": gh.mode(),
        "user": user,
        "hint": "Colle un Personal Access Token (classic) avec scopes repo + read:org, ou un fine-grained token avec Contents: Read."
    })))
}

#[derive(Deserialize)]
struct GhConnectBody {
    token: String,
}

async fn gh_connect(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<GhConnectBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let (user, _ws) = crate::auth_routes::current_workspace(&state, &headers).await?;
    let token = body.token.trim().to_string();
    let gh = AppState::github_from_token(&token);
    let u = gh.current_user().await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    if u.login.is_empty() {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": "token GitHub invalide"})),
        ));
    }
    crate::user_prefs::set_github_token(&state.pool, &user.uuid, &token)
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    if user.role == "instance_admin" {
        let _ = state.configure_github(&token).await;
    }
    Ok(Json(json!({
        "ok": true,
        "connected": true,
        "mode": "http",
        "user": {
            "login": u.login,
            "name": u.name,
            "html_url": u.html_url,
            "avatar_url": u.avatar_url,
        }
    })))
}

async fn gh_disconnect(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let (user, _ws) = crate::auth_routes::current_workspace(&state, &headers).await?;
    crate::user_prefs::set_github_token(&state.pool, &user.uuid, "")
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    if user.role == "instance_admin" {
        let _ = state.configure_github("").await;
    }
    Ok(Json(json!({"ok": true, "connected": false, "mode": "off"})))
}

async fn gh_repos(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let gh = caller_github(&state, &headers).await?;
    if gh.mode() != "http" {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            Json(
                json!({"error": "GitHub non connecté — ajoute ton token dans Paramètres → GitHub"}),
            ),
        ));
    }
    let repos = gh.list_repos().await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    Ok(Json(json!({"data": repos})))
}

async fn gh_branches(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((owner, repo)): Path<(String, String)>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let gh = caller_github(&state, &headers).await?;
    let branches = gh.list_branches(&owner, &repo).await.map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    Ok(Json(json!({"data": branches})))
}

#[derive(Deserialize)]
struct GhDetectBody {
    owner: String,
    repo: String,
    branch: Option<String>,
}

async fn gh_detect(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<GhDetectBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let gh = caller_github(&state, &headers).await?;
    if gh.mode() != "http" {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": "GitHub non connecté"})),
        ));
    }
    let result = crate::detect_svc::detect_github_repo(
        &gh,
        body.owner.trim(),
        body.repo.trim(),
        body.branch.as_deref(),
    )
    .await
    .map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e})),
        )
    })?;
    Ok(Json(json!({"ok": true, "detection": result})))
}

#[derive(Deserialize)]
struct ProjectDetectBody {
    /// If true, write detection onto the project row.
    apply: Option<bool>,
    /// Prefer GitHub remote over local workdir.
    from_github: Option<bool>,
}

async fn project_detect(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
    Json(body): Json<ProjectDetectBody>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let (_user, workspace) = crate::auth_routes::current_workspace(&state, &headers).await?;
    let project = auth_project(&state, &headers, &uuid).await?;
    if project.workspace_uuid != workspace.uuid && !project.workspace_uuid.is_empty() {
        return Err((
            axum::http::StatusCode::FORBIDDEN,
            Json(json!({"error": "Projet hors workspace"})),
        ));
    }

    let mut source = String::new();
    let detection = if body.from_github.unwrap_or(true) {
        if let Some(repo_url) = project.git_repository.as_deref() {
            if let Some((owner, repo)) = parse_github_owner_repo(repo_url) {
                source = format!("github:{owner}/{repo}");
                crate::detect_svc::detect_github_repo(
                    caller_github(&state, &headers).await?.as_ref(),
                    &owner,
                    &repo,
                    project.git_branch.as_deref(),
                )
                .await
                .map_err(|e| {
                    (
                        axum::http::StatusCode::BAD_REQUEST,
                        Json(json!({"error": e})),
                    )
                })?
            } else {
                source = "workdir".into();
                crate::detect_svc::detect_workdir(project.workdir.as_deref().unwrap_or(""))
            }
        } else {
            source = "workdir".into();
            crate::detect_svc::detect_workdir(project.workdir.as_deref().unwrap_or(""))
        }
    } else {
        source = "workdir".into();
        crate::detect_svc::detect_workdir(project.workdir.as_deref().unwrap_or(""))
    };

    let mut applied = false;
    if body.apply.unwrap_or(false) {
        let now = crate::state::now_str();
        let runtime_json = merge_detected_ports(&project.runtime_json, &detection);
        sqlx::query(
            r#"UPDATE projects SET
                build_pack = $1, port = $2, is_static = $3, publish_directory = $4,
                base_directory = $5, docker_compose_location = $6,
                test_command = COALESCE($7, test_command), runtime_json = $8, updated_at = $9
               WHERE uuid = $10"#,
        )
        .bind(&detection.build_pack)
        .bind(i64::from(detection.port))
        .bind(if detection.is_static { 1i64 } else { 0 })
        .bind(&detection.publish_directory)
        .bind(&detection.base_directory)
        .bind(&detection.docker_compose_location)
        .bind(&detection.test_command)
        .bind(&runtime_json)
        .bind(&now)
        .bind(&uuid)
        .execute(&state.pool)
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
        let _ = state
            .ports
            .upsert(&uuid, detection.port, None, Some("tcp"), true)
            .await;
        let project_for_url = auth_project(&state, &headers, &uuid).await?;
        if let Ok(Some(url)) = crate::routes::ensure_production_url(&state, &project_for_url).await
        {
            let _ =
                crate::routes::ensure_project_primary_domain(&state, &uuid, &url, detection.port)
                    .await;
        }
        applied = true;
    }

    let project = auth_project(&state, &headers, &uuid).await?;
    Ok(Json(json!({
        "ok": true,
        "source": source,
        "applied": applied,
        "detection": detection,
        "project": project,
    })))
}

fn merge_detected_ports(raw: &str, detection: &devforge_detect::DetectionResult) -> String {
    let mut spec = devforge_deploy::RuntimeSpec::from_json(raw).unwrap_or_default();
    for port in &detection.exposed_ports {
        if port.container == detection.port && port.protocol == "tcp" {
            continue;
        }
        let protocol = if port.protocol == "udp" { "udp" } else { "tcp" };
        let host = if port.host == 0 {
            port.container
        } else {
            port.host
        };
        if spec
            .ports
            .iter()
            .any(|p| p.host == host && p.container == port.container && p.protocol == protocol)
        {
            continue;
        }
        spec.ports.push(devforge_deploy::runtime::PublishedPort {
            host,
            container: port.container,
            protocol: protocol.into(),
        });
    }
    if spec.normalize().is_err() {
        return raw.to_string();
    }
    serde_json::to_string(&spec).unwrap_or_else(|_| raw.to_string())
}

pub(crate) fn parse_github_owner_repo(url: &str) -> Option<(String, String)> {
    let u = url.trim().trim_end_matches(".git");
    if let Some(rest) = u.strip_prefix("https://github.com/") {
        let mut parts = rest.split('/');
        let owner = parts.next()?.to_string();
        let repo = parts.next()?.to_string();
        return Some((owner, repo));
    }
    if let Some(rest) = u.strip_prefix("http://github.com/") {
        let mut parts = rest.split('/');
        let owner = parts.next()?.to_string();
        let repo = parts.next()?.to_string();
        return Some((owner, repo));
    }
    if u.matches('/').count() == 1 {
        let mut parts = u.split('/');
        return Some((parts.next()?.into(), parts.next()?.into()));
    }
    None
}

/// GitHub push webhook â†’ deploy matching project (by repo URL / full_name).
async fn github_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    // Ancien webhook par dépôt : coupé depuis Réglages › GitHub (retire-legacy), pas via env.
    if !crate::github_migration::legacy_webhook_enabled(&state.pool).await {
        return Err((
            axum::http::StatusCode::GONE,
            Json(json!({"error": "webhook par dépôt retiré : utilise l’app GitHub DevForge"})),
        ));
    }
    if !crate::github_migration::webhook_allowed() {
        return Err((
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "trop de livraisons, réessaie plus tard"})),
        ));
    }
    if let Ok(secret) = std::env::var("DEVFORGE_GITHUB_WEBHOOK_SECRET") {
        if !secret.is_empty() {
            let sig = headers
                .get("x-hub-signature-256")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if !verify_github_sig(&secret, &body, sig) {
                return Err((
                    axum::http::StatusCode::UNAUTHORIZED,
                    Json(json!({"error": "signature invalide"})),
                ));
            }
        } else if !insecure_webhooks_allowed() {
            return Err((
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "error": "DEVFORGE_GITHUB_WEBHOOK_SECRET vide — définis un secret ou DEVFORGE_ALLOW_INSECURE_WEBHOOK=1"
                })),
            ));
        }
    } else if !insecure_webhooks_allowed() {
        return Err((
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "DEVFORGE_GITHUB_WEBHOOK_SECRET requis (ou DEVFORGE_ALLOW_INSECURE_WEBHOOK=1 pour lab)"
            })),
        ));
    }
    let event = headers
        .get("x-github-event")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if event != "push" && event != "ping" {
        return Ok(Json(json!({"ok": true, "ignored": event})));
    }
    if event == "ping" {
        return Ok(Json(json!({"ok": true, "pong": true})));
    }

    let payload: Value = serde_json::from_slice(&body).map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    handle_push(&state, &payload, PushScope::Legacy)
        .await
        .map(Json)
}

/// Quels projets un push peut déployer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushScope {
    /// Webhook historique par dépôt : tous les projets du dépôt, sauf ceux migrés vers
    /// l'installation GitHub App (traités par le webhook app-level, pas de double déploiement).
    Legacy,
    /// Webhook app-level : uniquement les projets liés à cette installation.
    Installation(i64),
}

/// Projets ciblés par un push (sans effet de bord).
pub async fn push_target_projects(
    pool: &sqlx::PgPool,
    payload: &Value,
    scope: PushScope,
) -> Result<Vec<Project>, (axum::http::StatusCode, Json<Value>)> {
    let full_name = payload
        .pointer("/repository/full_name")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let html_url = payload
        .pointer("/repository/html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if full_name.is_empty() && html_url.is_empty() {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": "repository manquant"})),
        ));
    }

    let projects = sqlx::query_as::<_, Project>(
        r#"SELECT * FROM projects
           WHERE git_repository LIKE $1 OR git_repository LIKE $2 OR git_repository = $3
           ORDER BY updated_at DESC"#,
    )
    .bind(format!("%{full_name}%"))
    .bind(format!("%{html_url}%"))
    .bind(full_name)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;

    let app_mode = crate::github_auth::app_enabled(pool).await;
    let repo_id = payload.pointer("/repository/id").and_then(Value::as_i64);
    let links: Vec<(String, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT uuid, github_installation_id, github_repo_id FROM projects WHERE github_installation_id IS NOT NULL",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let link = |uuid: &str| links.iter().find(|l| l.0 == uuid).map(|l| (l.1, l.2));
    Ok(projects
        .into_iter()
        .filter(|p| match (scope, link(&p.uuid)) {
            (PushScope::Legacy, Some(_)) => !app_mode,
            (PushScope::Legacy, None) => true,
            (PushScope::Installation(id), Some((Some(i), r))) => {
                i == id && (r.is_none() || repo_id.is_none() || r == repo_id)
            }
            (PushScope::Installation(_), _) => false,
        })
        .collect())
}

/// Suppression de branche ou push de tag : rien à déployer.
pub fn push_skip_reason(payload: &Value) -> Option<&'static str> {
    if payload
        .get("deleted")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Some("deleted");
    }
    if payload
        .get("ref")
        .and_then(Value::as_str)
        .is_some_and(|r| r.starts_with("refs/tags/"))
    {
        return Some("tag");
    }
    None
}

/// Traitement d'un événement `push` partagé par les deux webhooks.
pub async fn handle_push(
    state: &AppState,
    payload: &Value,
    scope: PushScope,
) -> Result<Value, (axum::http::StatusCode, Json<Value>)> {
    if let Some(reason) = push_skip_reason(payload) {
        return Ok(json!({"ok": true, "ignored": reason}));
    }
    let state = state.clone();
    let branch_ref = payload
        .get("ref")
        .and_then(|v| v.as_str())
        .unwrap_or("refs/heads/main");
    let branch = branch_ref.strip_prefix("refs/heads/").unwrap_or(branch_ref);
    let sha = payload
        .pointer("/head_commit/id")
        .and_then(|v| v.as_str())
        .map(|s| s.chars().take(12).collect::<String>());
    let message = payload
        .pointer("/head_commit/message")
        .and_then(|v| v.as_str())
        .unwrap_or("webhook push")
        .lines()
        .next()
        .unwrap_or("webhook push")
        .to_string();

    let projects = push_target_projects(&state.pool, payload, scope).await?;

    // Environnement dev : branche `dev_branch` → conteneur dev séparé (tâche détachée).
    let dev_deployed =
        crate::dev_env::on_push(&state, &projects, branch, sha.as_deref(), &message).await;

    let mut deployed = Vec::new();
    for project in projects {
        // Filter: only auto-deploy if enabled for this project (default=1)
        if project.auto_deploy == 0 {
            tracing::info!(
                project_uuid = %project.uuid,
                project_name = %project.name,
                "Webhook push ignored: auto_deploy=0 (manual deploy only)"
            );
            continue;
        }

        let proj_branch = project.git_branch.as_deref().unwrap_or("main");
        if proj_branch != branch {
            continue;
        }
        let dep_uuid = crate::state::new_uuid();
        let now = crate::state::now_str();
        let _ = sqlx::query(
            r#"INSERT INTO deployments (
                uuid, project_id, status, git_sha, git_message, logs, finished_at, created_at, updated_at
            ) VALUES ($1, $2, 'queued', $3, $4, $5, NULL, $6, $7)"#,
        )
        .bind(&dep_uuid)
        .bind(project.id)
        .bind(sha.as_deref().unwrap_or("pending"))
        .bind(&message)
        .bind("[devforge] webhook push…\n")
        .bind(&now)
        .bind(&now)
        .execute(&state.pool)
        .await;

        let _ =
            sqlx::query("UPDATE projects SET status = 'deploying', updated_at = $1 WHERE id = $2")
                .bind(&now)
                .bind(project.id)
                .execute(&state.pool)
                .await;

        // Relance GitHub (« Re-run ») : on déploie exactement le commit demandé.
        let pin = payload.get("devforge_pin_sha").and_then(Value::as_str);
        let outcome = crate::routes::run_real_deploy_at(&state, &project, &dep_uuid, pin).await;
        if outcome.cancelled {
            deployed.push(json!({
                "project": project.uuid,
                "deployment": dep_uuid,
                "ok": false,
                "cancelled": true,
            }));
            continue;
        }
        let result = &outcome.result;
        let finished = crate::state::now_str();
        // Align with manual deploy status so sync/UI treat webhook deploys as success.
        let status = if result.ok { "success" } else { "failed" };
        let final_sha = result
            .git_sha
            .as_deref()
            .or(sha.as_deref())
            .unwrap_or("unknown");
        let wrote = crate::deploy_queue::finalize_if_active(
            &state.pool,
            &dep_uuid,
            status,
            final_sha,
            &result.logs,
            None,
            None,
            None,
        )
        .await;
        if !wrote {
            deployed.push(json!({
                "project": project.uuid,
                "deployment": dep_uuid,
                "ok": false,
                "cancelled": true,
            }));
            continue;
        }

        let project_status = if result.ok { "live" } else { "failed" };
        let _ = sqlx::query("UPDATE projects SET status = $1, updated_at = $2 WHERE id = $3")
            .bind(project_status)
            .bind(&finished)
            .bind(project.id)
            .execute(&state.pool)
            .await;

        // CRITICAL: Ensure Traefik after webhook deploy (same fix as manual deploy)
        if result.ok {
            if let Err(e) = state.proxy.ensure_traefik().await {
                tracing::error!(error = %e, project_uuid = %project.uuid, "Webhook deploy: failed to ensure Traefik");
            }
            crate::routes::on_deploy_success(&state, &project, &dep_uuid).await;
        } else {
            let state_clone = state.clone();
            let project_uuid = project.uuid.clone();
            let dep = dep_uuid.clone();
            tokio::spawn(async move {
                let _ = crate::routes::wake_coordinator_deploy_fail(
                    &state_clone,
                    &project_uuid,
                    &dep,
                    "Échec du déploiement (webhook)",
                    "",
                )
                .await;
            });
        }

        deployed.push(json!({
            "project": project.uuid,
            "deployment": dep_uuid,
            "ok": result.ok,
        }));
    }

    Ok(json!({"ok": true, "deployed": deployed, "dev_deployed": dev_deployed}))
}

fn verify_github_sig(secret: &str, body: &[u8], signature_header: &str) -> bool {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;

    let Some(hex_sig) = signature_header.strip_prefix("sha256=") else {
        return false;
    };

    if hex_sig.len() != 64 || !hex_sig.is_ascii() {
        return false;
    }

    let Ok(sig_bytes) = hex_sig
        .as_bytes()
        .chunks(2)
        .map(|chunk| {
            // chunk is exactly length 2, ASCII characters
            let s = std::str::from_utf8(chunk).unwrap_or("");
            u8::from_str_radix(s, 16)
        })
        .collect::<Result<Vec<u8>, _>>()
    else {
        return false;
    };

    // Use constant-time comparison via `verify_slice` to prevent timing attacks.
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&sig_bytes).is_ok()
}

fn insecure_webhooks_allowed() -> bool {
    matches!(
        std::env::var("DEVFORGE_ALLOW_INSECURE_WEBHOOK")
            .unwrap_or_default()
            .to_lowercase()
            .as_str(),
        "1" | "true" | "yes"
    )
}

async fn proxy_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    require_instance_admin(&state, &headers).await?;
    let executor = state.deploy.executor();

    let check_cmd = r#"docker inspect devforge-traefik --format '{{.State.Status}}|{{.Config.Image}}|{{.State.StartedAt}}' 2>/dev/null || echo 'missing'"#;
    let result = executor
        .exec("default", "", check_cmd, 30)
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;

    let output = result.output.trim();
    if output == "missing" {
        return Ok(Json(json!({
            "status": "missing",
            "container": "devforge-traefik",
            "running": false,
            "message": "Container Traefik absent"
        })));
    }

    let parts: Vec<&str> = output.split('|').collect();
    let status = parts.first().unwrap_or(&"unknown");
    let image = parts.get(1).unwrap_or(&"");
    let started = parts.get(2).unwrap_or(&"");

    Ok(Json(json!({
        "status": *status,
        "container": "devforge-traefik",
        "image": *image,
        "started_at": *started,
        "running": *status == "running",
        "network": "devforge"
    })))
}

async fn proxy_restart(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    require_instance_admin(&state, &headers).await?;
    let executor = state.deploy.executor();

    let restart_cmd = "docker restart devforge-traefik 2>&1";
    let result = executor
        .exec("default", "", restart_cmd, 60)
        .await
        .map_err(|e| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;

    if result.ok {
        Ok(Json(json!({
            "ok": true,
            "container": "devforge-traefik",
            "message": "Traefik redémarré",
            "output": result.output
        })))
    } else {
        Err((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "restart failed", "output": result.output})),
        ))
    }
}

async fn proxy_ensure(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    require_instance_admin(&state, &headers).await?;
    let result = state.proxy.ensure_traefik().await.map_err(|e| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;

    Ok(Json(result))
}

async fn system_health(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    require_instance_admin(&state, &headers).await?;
    let executor = state.deploy.executor();

    let mut health = json!({
        "ok": true,
        "timestamp": crate::state::now_str(),
        "components": {}
    });

    let traefik_check = executor.exec("default", "", 
        r#"docker inspect devforge-traefik --format '{{.State.Status}}' 2>/dev/null || echo 'missing'"#, 
        30).await;

    let traefik_status = traefik_check
        .map(|r| r.output.trim().to_string())
        .unwrap_or_else(|_| "error".to_string());

    let traefik_ok = traefik_status == "running";
    if !traefik_ok {
        health["ok"] = json!(false);
    }

    health["components"]["traefik"] = json!({
        "status": traefik_status,
        "healthy": traefik_ok,
        "message": if traefik_ok { "Traefik opérationnel" } else { "Traefik absent ou arrêté" }
    });

    Ok(Json(health))
}
