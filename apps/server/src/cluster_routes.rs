//! Cluster HTTP API — invitations, join, heartbeat, add-via-SSH.

use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::Response,
    routing::{delete, get, patch, post},
    Json, Router,
};
use chrono::Utc;
use devforge_cluster::{
    align_self_container_script, collect_node_metrics, diagnostic_command, AddNodeRequest,
    HeartbeatPayload, JoinRequest, LeaderClient, LocalClusterState, NodeRole, NodeStatus,
    LEADER_NODE_ID,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::state::AppState;

static JOIN_HITS: once_cell::sync::Lazy<Mutex<HashMap<String, (u32, Instant)>>> =
    once_cell::sync::Lazy::new(|| Mutex::new(HashMap::new()));

/// Pull Docker lancé par le leader : le job d’installeur encore en mémoire sur
/// l’ancien worker ne doit pas réafficher le 404 GitHub pendant le pull.
static CONTAINER_UPDATE_AT: once_cell::sync::Lazy<Mutex<HashMap<String, Instant>>> =
    once_cell::sync::Lazy::new(|| Mutex::new(HashMap::new()));

/// Lancement distant : la requête du navigateur ne doit pas attendre le pull.
/// Cloudflare (web.jeser.app) rend un 502 si l’origine ne répond pas en ~100 s.
enum RemoteLaunch {
    Pending,
    Failed(String),
}

struct RemoteLaunchNote {
    at: Instant,
    state: RemoteLaunch,
}

static REMOTE_LAUNCH: once_cell::sync::Lazy<Mutex<HashMap<String, RemoteLaunchNote>>> =
    once_cell::sync::Lazy::new(|| Mutex::new(HashMap::new()));

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/cluster/nodes", get(list_nodes).post(add_node))
        .route(
            "/api/v1/cluster/nodes/{id}",
            patch(patch_node).delete(remove_node),
        )
        .route("/api/v1/cluster/nodes/{id}/projects", get(node_projects))
        .route(
            "/api/v1/cluster/nodes/{id}/reassign",
            post(reassign_projects),
        )
        .route("/api/v1/cluster/nodes/{id}/logs", get(node_logs))
        .route(
            "/api/v1/cluster/nodes/{id}/update",
            get(node_update_status).post(node_update_start),
        )
        .route("/api/v1/cluster/update-workers", post(update_workers))
        .route(
            "/api/v1/cluster/invites",
            get(list_invites).post(create_invite),
        )
        .route("/api/v1/cluster/invites/{id}", delete(revoke_invite))
        .route("/api/v1/cluster/join", post(join_node))
        .route("/api/v1/cluster/heartbeat", post(heartbeat))
        .route(
            "/api/v1/cluster/local",
            get(local_state).post(local_join).patch(local_patch),
        )
        .route("/api/v1/cluster/pending", get(cluster_pending))
        .route("/api/v1/cluster/adopt", post(cluster_adopt))
        .route("/api/v1/cluster/discover", post(cluster_discover))
        .route("/api/v1/cluster/adopt-remote", post(cluster_adopt_remote))
        .route("/api/v1/cluster/node-image", get(cluster_node_image))
        .route(
            "/api/v1/cluster/settings",
            get(cluster_settings).patch(patch_cluster_settings),
        )
        .route("/api/v1/cluster/rebalance", post(rebalance))
        .route("/api/v1/cluster/reopen-writes", post(reopen_cluster_writes))
}

pub fn internal_cluster_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/internal/cluster-snapshot",
            get(cluster_snapshot).post(accept_cluster_snapshot),
        )
        .route("/internal/failover/status", get(failover_status))
        .route("/internal/failover/demote", post(failover_demote))
        .route("/internal/failover/quiesce", post(failover_quiesce))
        .route("/internal/failover/resume", post(failover_resume))
        .layer(DefaultBodyLimit::max(512 * 1024 * 1024))
}

async fn require_admin(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<crate::auth_routes::UserRow, (StatusCode, Json<Value>)> {
    let (user, _) = crate::auth_routes::current_workspace(state, headers).await?;
    if user.role != "instance_admin" {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Réservé à l’administrateur d’instance"})),
        ));
    }
    Ok(user)
}

fn map_err(e: devforge_shared::DevForgeError) -> (StatusCode, Json<Value>) {
    let msg = e.to_string();
    let status = if msg.contains("not found") || msg.contains("inconnu") {
        StatusCode::NOT_FOUND
    } else if msg.contains("invalide") || msg.contains("révoquée") || msg.contains("expirée") {
        StatusCode::UNAUTHORIZED
    } else {
        StatusCode::BAD_REQUEST
    };
    (status, Json(json!({"error": msg})))
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    crate::auth_routes::bearer_from(headers)
}

fn rate_limit_join(headers: &HeaderMap) -> Result<(), (StatusCode, Json<Value>)> {
    let ip = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(',').next().unwrap_or(s).trim().to_string())
        .unwrap_or_else(|| "local".into());
    let mut g = JOIN_HITS.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    g.retain(|_, (_, t)| now.duration_since(*t) < Duration::from_secs(60));
    let entry = g.entry(ip).or_insert((0, now));
    if now.duration_since(entry.1) > Duration::from_secs(60) {
        *entry = (0, now);
    }
    entry.0 += 1;
    if entry.0 > 20 {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "Trop de tentatives de join"})),
        ));
    }
    Ok(())
}

async fn instance_url(state: &AppState) -> String {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT instance_url FROM instance_settings WHERE id = 1")
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten();
    row.map(|r| r.0)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "http://127.0.0.1:8000".into())
}

async fn list_nodes(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    let local = state.cluster.local().await.map_err(map_err)?;
    let mut nodes = state.cluster.list_nodes().await.map_err(map_err)?;
    let counts = project_counts_by_node(&state).await;
    let leader_metrics = collect_node_metrics();
    if let Some(ip) = leader_metrics.public_ip.as_deref() {
        crate::dns::note_public_ip(&state, "default", ip).await;
    }
    for n in &mut nodes {
        if n.role == NodeRole::Leader || n.id == local.node_id {
            n.metrics = leader_metrics.clone();
        }
    }
    Ok(Json(json!({
        "ok": true,
        "preferred_leader_id": local.preferred_leader_id,
        "preferred_leader_url": local.preferred_leader_url,
        "acting_leader": local.acting_leader,
        "acting_node_id": local.node_id,
        "writes_fenced": local.writes_fenced,
        "leader_version": state.updater.current_version(),
        "placement_auto": placement_auto_enabled(&state).await,
        "nodes": nodes.iter().map(|n| {
            let mut v = devforge_cluster::ClusterFacade::node_json(n);
            let key = normalize_server_id(&n.id);
            v["project_count"] = json!(counts.get(&key).copied().unwrap_or(0));
            let advertise_ok = n.role == NodeRole::Leader
                || (!n.advertise_url.trim().is_empty()
                    && !devforge_cluster::is_loopback_advertise_url(&n.advertise_url));
            let ingress_ready = !n.ingress_host.trim().is_empty();
            v["advertise_ok"] = json!(advertise_ok);
            v["ingress_ready"] = json!(ingress_ready);
            v["placement_eligible"] = json!(
                !n.drained
                    && n.status == NodeStatus::Online
                    && (n.role == NodeRole::Leader || advertise_ok)
            );
            if n.role == NodeRole::Worker && !advertise_ok {
                v["advertise_hint"] = json!(
                    "URL d’annonce loopback ou vide — le leader ne peut pas joindre ce worker (corrige l’IP LAN)"
                );
            }
            v
        }).collect::<Vec<_>>(),
    })))
}

async fn add_node(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<AddNodeRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let admin = require_admin(&state, &headers).await?;
    let leader_url = instance_url(&state).await;
    let (key, _) = crate::auth_routes::ssh_key_paths();
    let identity = if key.is_file() { Some(key) } else { None };
    let image = state.updater.config().image.clone();
    let node = state
        .cluster
        .add_via_ssh(body, &leader_url, identity, &image, &admin.uuid)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({
        "ok": true,
        "node": devforge_cluster::ClusterFacade::node_json(&node),
    })))
}

#[derive(Deserialize)]
struct RemoveQuery {
    #[serde(default)]
    reassign_to: Option<String>,
}

#[derive(Deserialize)]
struct PatchNodeBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    drained: Option<bool>,
    #[serde(default)]
    advertise_url: Option<String>,
    #[serde(default)]
    ingress_host: Option<String>,
}

async fn patch_node(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<PatchNodeBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    if body.name.is_none()
        && body.drained.is_none()
        && body.advertise_url.is_none()
        && body.ingress_host.is_none()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error": "Rien à modifier (name / drained / advertise_url / ingress_host)"}),
            ),
        ));
    }
    let node = state
        .cluster
        .patch_node(
            &id,
            body.name,
            body.drained,
            body.advertise_url,
            body.ingress_host.clone(),
        )
        .await
        .map_err(map_err)?;
    if body.ingress_host.is_some() {
        let rows: Vec<(String,)> = sqlx::query_as(
            r#"SELECT uuid FROM projects
               WHERE COALESCE(NULLIF(trim(COALESCE(server_id, '')), ''), 'default') = $1"#,
        )
        .bind(normalize_server_id(&id))
        .fetch_all(&state.pool)
        .await
        .unwrap_or_default();
        for (uuid,) in rows {
            crate::dns::sync_project(&state, &uuid).await;
        }
    }
    Ok(Json(json!({
        "ok": true,
        "node": devforge_cluster::ClusterFacade::node_json(&node),
    })))
}

async fn remove_node(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<RemoveQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    let count = count_projects_on_node(&state, &id)
        .await
        .map_err(map_err_sql)?;
    if count > 0 {
        if let Some(target) = q
            .reassign_to
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            reassign_all_from(&state, &id, target).await?;
        } else {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": format!("{count} projet(s) sont encore sur ce nœud. Réassigne-les ou passe reassign_to."),
                    "project_count": count,
                })),
            ));
        }
    }
    let deleted = state.cluster.remove_node(&id).await.map_err(map_err)?;
    if !deleted {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": format!("nœud {id} introuvable")})),
        ));
    }
    Ok(Json(json!({"ok": true, "deleted": id})))
}

#[derive(Deserialize)]
struct InviteBody {
    #[serde(default)]
    leader_url: Option<String>,
    #[serde(default)]
    ttl_hours: Option<i64>,
}

async fn create_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<InviteBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let admin = require_admin(&state, &headers).await?;
    let url = body
        .leader_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or(instance_url(&state).await);
    let invite = state
        .cluster
        .create_invite(&admin.uuid, &url, body.ttl_hours.unwrap_or(24))
        .await
        .map_err(map_err)?;
    Ok(Json(json!({
        "ok": true,
        "invite": {
            "id": invite.id,
            "token": invite.token,
            "leader_url": invite.leader_url,
            "code": invite.token,
            "expires_at": invite.expires_at,
        }
    })))
}

async fn list_invites(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    let rows = state.cluster.list_invites().await.map_err(map_err)?;
    Ok(Json(json!({
        "ok": true,
        "invites": rows.iter().map(|t| json!({
            "id": t.id,
            "expires_at": t.expires_at,
            "revoked_at": t.revoked_at,
            "created_at": t.created_at,
        })).collect::<Vec<_>>(),
    })))
}

async fn revoke_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    let ok = state.cluster.revoke_invite(&id).await.map_err(map_err)?;
    Ok(Json(json!({"ok": ok})))
}

async fn join_node(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(body): Json<JoinRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    rate_limit_join(&headers)?;
    let local = state.cluster.local().await.map_err(map_err)?;
    if local.role == NodeRole::Worker {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Cette instance est un worker, pas un leader"})),
        ));
    }
    let leader_url = instance_url(&state).await;
    let joined = state
        .cluster
        .join(body, &leader_url)
        .await
        .map_err(map_err)?;
    let sid = joined.node.id.clone();
    let st = state.clone();
    tokio::spawn(async move {
        crate::dns::provision_node(&st, &sid).await;
    });
    Ok(Json(json!(joined)))
}

async fn heartbeat(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(body): Json<HeartbeatPayload>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let secret = bearer(&headers).ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "secret nœud requis"})),
        )
    })?;
    let ack = state
        .cluster
        .heartbeat_ack(&secret, body.clone())
        .await
        .map_err(map_err)?;
    if let Some(ip) = body.metrics.as_ref().and_then(|m| m.public_ip.clone()) {
        crate::dns::note_public_ip(&state, &body.node_id, &ip).await;
    }
    let need = state
        .cluster
        .store()
        .get_node(&body.node_id)
        .await
        .ok()
        .flatten()
        .map(|n| n.ingress_host.trim().is_empty())
        .unwrap_or(false);
    if need {
        let sid = body.node_id.clone();
        let st = state.clone();
        tokio::spawn(async move {
            crate::dns::provision_node(&st, &sid).await;
        });
    }
    let mut value = serde_json::to_value(&ack).unwrap_or_else(|_| json!({"ok": true}));
    if let Ok(local) = state.cluster.local().await {
        if let Some(ad) =
            crate::control_pg::replication_advertisement(&local.advertise_url, &local.leader_url)
        {
            value["repl_host"] = json!(ad.host);
            value["repl_port"] = json!(ad.port);
            value["repl_password"] = json!(ad.password);
        }
    }
    Ok(Json(value))
}

async fn local_state(
    State(state): State<AppState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let local = state.cluster.local().await.map_err(map_err)?;
    Ok(Json(crate::worker::local_status_value(
        &local,
        state.updater.current_version(),
    )))
}

#[derive(Deserialize)]
struct LocalPatchBody {
    #[serde(default)]
    leader_url: Option<String>,
    #[serde(default)]
    advertise_url: Option<String>,
}

async fn local_patch(
    State(state): State<AppState>,
    Json(body): Json<LocalPatchBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if body.leader_url.is_none() && body.advertise_url.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Rien à modifier (leader_url / advertise_url)"})),
        ));
    }
    let local = state
        .cluster
        .patch_local(body.leader_url, body.advertise_url)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({
        "ok": true,
        "role": local.role,
        "leader_url": local.leader_url,
        "advertise_url": local.advertise_url,
        "node_id": local.node_id,
        "node_name": local.node_name,
    })))
}

#[derive(Deserialize)]
struct LocalJoinBody {
    #[serde(default)]
    leader_url: String,
    token: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    advertise_url: Option<String>,
}

async fn local_join(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<LocalJoinBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let local = state.cluster.local().await.map_err(map_err)?;
    if local.role == NodeRole::Worker && !local.node_secret.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Cette instance a déjà rejoint un cluster"})),
        ));
    }
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&state.pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    if count.0 > 0 {
        let _ = require_admin(&state, &headers).await?;
    }

    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(hostname_fallback);
    let advertise_url = if let Some(u) = body
        .advertise_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        u.trim_end_matches('/').to_string()
    } else {
        let from_settings = instance_url(&state).await;
        if !from_settings.is_empty() && !devforge_cluster::is_loopback_advertise_url(&from_settings)
        {
            from_settings
        } else {
            String::new()
        }
    };
    let advertise_url = match devforge_cluster::validate_worker_advertise_url(&advertise_url) {
        Ok(u) => u,
        Err(msg) => {
            let dns = crate::dns::load(&state).await;
            let hint = if crate::dns::configured(&dns) {
                format!(
                    "{msg}. DNS {} actif : utilise le hostname / domaine public du nœud (pas l’IP machine ni localhost).",
                    if dns.provider.is_empty() {
                        "domaine"
                    } else {
                        dns.provider.as_str()
                    }
                )
            } else {
                format!(
                    "{msg}. Indique une URL d’annonce (domaine public ou IP LAN joignable depuis le leader)."
                )
            };
            return Err((StatusCode::BAD_REQUEST, Json(json!({ "error": hint }))));
        }
    };

    let (leader_url, token) = devforge_cluster::parse_join_invite(&body.token, &body.leader_url)
        .map_err(|msg| (StatusCode::BAD_REQUEST, Json(json!({"error": msg}))))?;

    let client = LeaderClient::new(&leader_url);
    let joined = client
        .join(&JoinRequest {
            token,
            name: name.clone(),
            advertise_url: advertise_url.clone(),
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            capabilities: vec!["docker".into()],
            ..Default::default()
        })
        .await
        .map_err(map_err)?;

    let next = LocalClusterState {
        role: NodeRole::Worker,
        leader_url: joined.leader_url.clone(),
        node_id: joined.node.id.clone(),
        node_secret: joined.secret.clone(),
        node_name: name,
        advertise_url: advertise_url.clone(),
        preferred_leader_id: devforge_cluster::LEADER_NODE_ID.into(),
        preferred_leader_url: joined.leader_url.clone(),
        ..Default::default()
    };
    state.cluster.set_local(&next).await.map_err(map_err)?;
    // Même boucle qu’au boot : heartbeat + roster + réplique/snapshot + élection intérim.
    // L’ancienne boucle « heartbeat seul » laissait un worker enrôlé à chaud sans failover
    // jusqu’au prochain redémarrage du process.
    crate::worker::maybe_start_heartbeat(&state).await;

    Ok(Json(json!({
        "ok": true,
        "role": "worker",
        "node": devforge_cluster::ClusterFacade::node_json(&joined.node),
        "leader_url": joined.leader_url,
    })))
}

fn hostname_fallback() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "worker".into())
}

fn listen_port() -> u16 {
    std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8000)
}

async fn user_count(state: &AppState) -> Result<i64, (StatusCode, Json<Value>)> {
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&state.pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    Ok(count.0)
}

/// Instance neuve non configurée, adoptable depuis un leader.
async fn is_adoptable(state: &AppState) -> Result<bool, (StatusCode, Json<Value>)> {
    let count = user_count(state).await?;
    if count > 0 {
        return Ok(false);
    }
    let local = state.cluster.local().await.map_err(map_err)?;
    Ok(local.role != NodeRole::Worker || local.node_secret.is_empty())
}

async fn cluster_pending(
    State(state): State<AppState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pending = is_adoptable(&state).await?;
    if !pending {
        return Ok(Json(json!({ "pending": false })));
    }
    let hostname = devforge_cluster::machine_hostname();
    let port = listen_port();
    let lan_urls = devforge_cluster::local_lan_urls(port);
    Ok(Json(json!({
        "pending": true,
        "name": hostname,
        "hostname": hostname,
        "version": state.updater.current_version(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "listen_port": port,
        "lan_urls": lan_urls,
    })))
}

#[derive(Deserialize)]
struct AdoptBody {
    leader_url: String,
    token: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    advertise_url: Option<String>,
}

/// Adoption poussée par un leader : même effet que `POST /cluster/local` (join).
async fn cluster_adopt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<AdoptBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    rate_limit_join(&headers)?;
    if !is_adoptable(&state).await? {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "Cette instance n’est plus en attente (déjà configurée ou worker)"
            })),
        ));
    }
    local_join(
        State(state),
        headers,
        Json(LocalJoinBody {
            leader_url: body.leader_url,
            token: body.token,
            name: body.name,
            advertise_url: body.advertise_url,
        }),
    )
    .await
}

async fn cluster_discover(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    let local = state.cluster.local().await.map_err(map_err)?;
    if local.role == NodeRole::Worker && !local.acting_leader {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Découverte réservée au leader"})),
        ));
    }

    let ports = devforge_cluster::discovery_ports(&[]);
    let mut exclude = vec![instance_url(&state).await];
    exclude.extend(devforge_cluster::local_lan_urls(listen_port()));
    if !local.advertise_url.is_empty() {
        exclude.push(local.advertise_url.clone());
    }

    let peers = devforge_cluster::discover_pending_peers(
        &ports,
        &exclude,
        Duration::from_millis(400),
        Duration::from_secs(8),
        64,
    )
    .await;

    Ok(Json(json!({
        "ok": true,
        "peers": peers.iter().map(|p| json!({
            "url": p.url,
            "name": p.name,
            "hostname": p.hostname,
            "version": p.version,
            "os": p.os,
            "arch": p.arch,
            "listen_port": p.listen_port,
            "lan_urls": p.lan_urls,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
struct AdoptRemoteBody {
    target_url: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    advertise_url: Option<String>,
}

async fn cluster_adopt_remote(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<AdoptRemoteBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let admin = require_admin(&state, &headers).await?;
    let local = state.cluster.local().await.map_err(map_err)?;
    if local.role == NodeRole::Worker && !local.acting_leader {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Adoption réservée au leader"})),
        ));
    }

    let target = body.target_url.trim().trim_end_matches('/').to_string();
    if target.is_empty()
        || !(target.starts_with("http://") || target.starts_with("https://"))
        || devforge_cluster::is_loopback_advertise_url(&target)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "URL cible invalide (http(s) LAN, pas localhost)"})),
        ));
    }

    let advertise_url = body
        .advertise_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_end_matches('/').to_string())
        .unwrap_or_else(|| target.clone());
    let advertise_url = match devforge_cluster::validate_worker_advertise_url(&advertise_url) {
        Ok(u) => u,
        Err(msg) => {
            return Err((StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))));
        }
    };

    let mut leader_url = instance_url(&state).await;
    if leader_url.trim().is_empty() || devforge_cluster::is_loopback_advertise_url(&leader_url) {
        // Le worker doit joindre le leader via le LAN, pas 127.0.0.1.
        if let Some(lan) = devforge_cluster::local_lan_urls(listen_port())
            .into_iter()
            .next()
        {
            leader_url = lan;
        }
    }
    if leader_url.trim().is_empty() || devforge_cluster::is_loopback_advertise_url(&leader_url) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "Configure l’URL d’instance (Settings → Général) avec une adresse LAN joignable, ou fixe PORT et une interface réseau."
            })),
        ));
    }

    let invite = state
        .cluster
        .create_invite(&admin.uuid, &leader_url, 1)
        .await
        .map_err(map_err)?;

    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;

    let adopt_url = format!("{target}/api/v1/cluster/adopt");
    let resp = client
        .post(&adopt_url)
        .json(&json!({
            "leader_url": invite.leader_url,
            "token": invite.token,
            "name": name,
            "advertise_url": advertise_url,
        }))
        .send()
        .await
        .map_err(|e| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "error": format!("Impossible de joindre l’instance cible : {e}")
                })),
            )
        })?;

    let status = resp.status();
    let body_json: Value = resp.json().await.unwrap_or_else(|_| json!({}));
    if !status.is_success() {
        let err = body_json
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Adoption refusée par l’instance cible");
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": err, "target_status": status.as_u16() })),
        ));
    }

    Ok(Json(json!({
        "ok": true,
        "target_url": target,
        "advertise_url": advertise_url,
        "node": body_json.get("node").cloned().unwrap_or(Value::Null),
        "leader_url": body_json.get("leader_url").cloned().unwrap_or(json!(invite.leader_url)),
    })))
}

fn is_node_image_asset(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("devforge-node")
        && (n.ends_with(".img.xz") || n.ends_with(".img"))
        && !n.contains("windows")
        && !n.contains("flatpak")
}

/// Résout l’image USB/SSD flashable publiée sur GitHub Releases.
async fn cluster_node_image(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    let cfg = state.updater.config();
    let owner = &cfg.repo_owner;
    let repo = &cfg.repo_name;
    let api = format!("https://api.github.com/repos/{owner}/{repo}/releases?per_page=15");

    let mut req = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?
        .get(&api)
        .header("User-Agent", "DevForge-Cluster")
        .header("Accept", "application/vnd.github+json");

    // Token instance GitHub si dispo (rate-limit / repo privé).
    if let Some(token) = state.github.instance_token() {
        if !token.trim().is_empty() {
            req = req.bearer_auth(token.trim());
        }
    }

    let resp = req.send().await.map_err(|e| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": format!("GitHub Releases injoignable : {e}")})),
        )
    })?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": format!(
                    "GitHub {status}: {}",
                    body.chars().take(180).collect::<String>()
                )
            })),
        ));
    }

    let releases: Value = resp.json().await.map_err(|e| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": format!("JSON releases: {e}")})),
        )
    })?;
    let Some(arr) = releases.as_array() else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "Aucune release GitHub"})),
        ));
    };

    for rel in arr {
        let draft = rel.get("draft").and_then(|v| v.as_bool()).unwrap_or(false);
        let pre = rel
            .get("prerelease")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if draft || (cfg.channel == "stable" && pre) {
            continue;
        }
        let tag = rel
            .get("tag_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim_start_matches('v');
        let html_url = rel.get("html_url").and_then(|v| v.as_str()).unwrap_or("");
        let assets = rel
            .get("assets")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut matched: Option<&Value> = None;
        for a in &assets {
            let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if is_node_image_asset(name) {
                // Préférer .img.xz
                if name.to_ascii_lowercase().ends_with(".img.xz") {
                    matched = Some(a);
                    break;
                }
                if matched.is_none() {
                    matched = Some(a);
                }
            }
        }
        if let Some(a) = matched {
            let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let url = a
                .get("browser_download_url")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let size = a.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
            if url.is_empty() {
                continue;
            }
            return Ok(Json(json!({
                "ok": true,
                "available": true,
                "version": tag,
                "name": name,
                "url": url,
                "size": size,
                "release_url": html_url,
                "hint": "Flashe avec balenaEtcher ou Rufus (mode DD), puis boot USB. Écran En attente ou Cluster → Trouver des nœuds.",
            })));
        }
    }

    // Fallback URL conventionnelle sur la version courante / latest check.
    let ver = cfg.current_version.trim_start_matches('v');
    let fallback_name = format!("DevForge-Node-{ver}-amd64.img.xz");
    let fallback_url =
        format!("https://github.com/{owner}/{repo}/releases/download/v{ver}/{fallback_name}");
    Ok(Json(json!({
        "ok": true,
        "available": false,
        "version": ver,
        "name": fallback_name,
        "url": fallback_url,
        "size": 0,
        "release_url": format!("https://github.com/{owner}/{repo}/releases"),
        "hint": "L’image n’est pas encore attachée à une release récente. Le lien pointe vers la version courante — vérifie la page Releases si le téléchargement échoue.",
    })))
}

/// `include_advertise` : n’envoyer l’URL du nœud que lors d’un PATCH local,
/// pour ne pas écraser une adresse corrigée depuis le leader.
pub async fn send_heartbeat(
    cluster: &devforge_cluster::ClusterFacade,
    include_advertise: bool,
) -> bool {
    let local = match cluster.local().await {
        Ok(l) => l,
        Err(_) => return false,
    };
    if local.role != NodeRole::Worker || local.node_secret.is_empty() {
        return false;
    }
    let client = LeaderClient::new(&local.leader_url);
    let advertise_url = if include_advertise && !local.advertise_url.trim().is_empty() {
        Some(local.advertise_url.clone())
    } else {
        None
    };
    if let Err(e) = client
        .heartbeat(
            &local.node_secret,
            &HeartbeatPayload {
                node_id: local.node_id.clone(),
                advertise_url,
                os: Some(std::env::consts::OS.into()),
                arch: Some(std::env::consts::ARCH.into()),
                capabilities: Some(vec!["docker".into()]),
                metrics: Some(collect_node_metrics()),
            },
        )
        .await
    {
        tracing::warn!(error = %e, "cluster heartbeat");
        return false;
    }
    true
}

pub(crate) fn normalize_server_id(id: &str) -> String {
    let t = id.trim();
    if t.is_empty() {
        "default".into()
    } else {
        t.to_string()
    }
}

fn map_err_sql(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": e.to_string()})),
    )
}

async fn project_counts_by_node(state: &AppState) -> std::collections::HashMap<String, i64> {
    let rows: Vec<(Option<String>, i64)> = sqlx::query_as(
        r#"SELECT NULLIF(trim(COALESCE(server_id, '')), ''), COUNT(*) FROM projects GROUP BY 1"#,
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    let mut map = std::collections::HashMap::new();
    for (sid, n) in rows {
        let key = normalize_server_id(sid.as_deref().unwrap_or(""));
        *map.entry(key).or_insert(0) += n;
    }
    map
}

pub async fn placement_auto_enabled(state: &AppState) -> bool {
    let row: Option<(i64,)> =
        sqlx::query_as("SELECT COALESCE(placement_auto, 1) FROM instance_settings WHERE id = 1")
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten();
    row.map(|(v,)| v != 0).unwrap_or(true)
}

/// Résout le nœud cible : `auto` / vide → placement ; sinon id explicite.
pub async fn resolve_server_id(state: &AppState, requested: Option<&str>) -> String {
    let raw = requested.map(str::trim).unwrap_or("");
    let auto = raw.is_empty() || raw.eq_ignore_ascii_case("auto");
    if !auto {
        return normalize_server_id(raw);
    }
    if !placement_auto_enabled(state).await {
        return LEADER_NODE_ID.to_string();
    }
    let nodes = state.cluster.list_nodes().await.unwrap_or_default();
    let counts_i64 = project_counts_by_node(state).await;
    let counts: std::collections::HashMap<String, u32> = counts_i64
        .into_iter()
        .map(|(k, v)| (k, v.max(0) as u32))
        .collect();
    if let Some((id, _)) = devforge_cluster::pick_placement(
        &nodes,
        &counts,
        &devforge_cluster::PlacementWeights::default(),
    ) {
        return normalize_server_id(&id);
    }
    LEADER_NODE_ID.to_string()
}

/// Si le nœud courant est mort / drainé / worker loopback, re-place (placement auto).
pub async fn ensure_live_server_id(state: &AppState, current: &str) -> String {
    let sid = normalize_server_id(current);
    let ok = match state.cluster.store().get_node(&sid).await {
        Ok(Some(n)) => {
            !n.drained
                && n.status == NodeStatus::Online
                && (n.role == NodeRole::Leader
                    || (!n.advertise_url.trim().is_empty()
                        && !devforge_cluster::is_loopback_advertise_url(&n.advertise_url)))
        }
        _ => false,
    };
    if ok {
        return sid;
    }
    if placement_auto_enabled(state).await {
        return resolve_server_id(state, Some("auto")).await;
    }
    sid
}

/// Après le délai stale, les apps d’un nœud muet partent sur un nœud vivant
/// et y sont redéployées. Le premier passage attend les heartbeats de boot.
pub fn spawn_evacuate_watch(state: AppState) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(50)).await;
        loop {
            evacuate_stale_nodes(&state).await;
            tokio::time::sleep(Duration::from_secs(15)).await;
        }
    });
}

async fn evacuate_stale_nodes(state: &AppState) {
    let local = match state.cluster.local().await {
        Ok(l) => l,
        Err(_) => return,
    };
    if local.writes_fenced || local.role != NodeRole::Leader {
        return;
    }
    let nodes = match state.cluster.list_nodes().await {
        Ok(n) => n,
        Err(_) => return,
    };
    let dead = devforge_cluster::nodes_to_evacuate(&nodes, &local.node_id);
    if dead.is_empty() {
        return;
    }
    let weights = devforge_cluster::PlacementWeights::default();
    let counts_i64 = project_counts_by_node(state).await;
    let mut counts: HashMap<String, u32> = counts_i64
        .into_iter()
        .map(|(k, v)| (k, v.max(0) as u32))
        .collect();

    for node in dead {
        let from = normalize_server_id(&node.id);
        let projects = sqlx::query_as::<_, crate::state::Project>(
            r#"SELECT * FROM projects
               WHERE COALESCE(NULLIF(trim(COALESCE(server_id, '')), ''), 'default') = $1
                 AND status IN ('live', 'unhealthy', 'unrouted', 'failed')"#,
        )
        .bind(&from)
        .fetch_all(&state.pool)
        .await
        .unwrap_or_default();

        for mut project in projects {
            if project_deploy_in_flight(state, project.id).await {
                continue;
            }
            let repo = project.git_repository.as_deref().unwrap_or("").trim();
            let workdir = project.workdir.as_deref().unwrap_or("").trim();
            if repo.is_empty() && workdir.is_empty() {
                continue;
            }
            *counts.entry(from.clone()).or_insert(0) =
                counts.get(&from).copied().unwrap_or(0).saturating_sub(1);
            let Some((to, _)) = devforge_cluster::pick_placement(&nodes, &counts, &weights) else {
                *counts.entry(from.clone()).or_insert(0) += 1;
                continue;
            };
            let to = normalize_server_id(&to);
            if to == from {
                *counts.entry(from.clone()).or_insert(0) += 1;
                continue;
            }
            *counts.entry(to.clone()).or_insert(0) += 1;
            let retired = if node.status != NodeStatus::Offline {
                match crate::project_pg::relocate_project_postgres(state, &project.uuid, &from, &to)
                    .await
                {
                    Ok(instances) => instances,
                    Err(e) => {
                        tracing::warn!(
                            project = %project.uuid,
                            error = %e,
                            "postgres non copié pendant l'évacuation"
                        );
                        Vec::new()
                    }
                }
            } else {
                match crate::project_pg::recover_offline_postgres(state, &project.uuid, &to).await {
                    Ok(()) => Vec::new(),
                    Err(e) => {
                        tracing::warn!(
                            project = %project.uuid,
                            node = %node.id,
                            error = %e,
                            "nœud hors ligne : postgres non récupéré"
                        );
                        Vec::new()
                    }
                }
            };
            let now = Utc::now().to_rfc3339();
            if sqlx::query("UPDATE projects SET server_id = $1, updated_at = $2 WHERE uuid = $3")
                .bind(&to)
                .bind(&now)
                .bind(&project.uuid)
                .execute(&state.pool)
                .await
                .is_err()
            {
                continue;
            }
            crate::project_pg::retire_postgres_sources(state, &from, &retired).await;
            project.server_id = Some(to.clone());
            crate::dns::sync_project(state, &project.uuid).await;
            tracing::info!(
                project = %project.uuid,
                from = %from,
                to = %to,
                "nœud muet : application replacée"
            );
            let message = format!("Reprise : le nœud {} ne répond plus", node.name);
            crate::auto_deploy::deploy_project(state, &project, &message, None).await;
        }
    }
}

async fn project_deploy_in_flight(state: &AppState, project_id: i64) -> bool {
    let row: Option<(i64,)> = sqlx::query_as(
        "SELECT COUNT(*) FROM deployments WHERE project_id = $1 AND environment = 'production' AND status IN ('running', 'queued', 'building')",
    )
    .bind(project_id)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten();
    row.map(|(c,)| c > 0).unwrap_or(false)
}

async fn reopen_cluster_writes(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    let mut local = state.cluster.local().await.map_err(map_err)?;
    if local.acting_leader {
        let _ = crate::control_pg::resume_after_clone().await;
        local.acting_leader = false;
    }
    local.writes_fenced = false;
    state.cluster.set_local(&local).await.map_err(map_err)?;
    let path = devforge_cluster::reopen_hold_path();
    if let Some(parent) = path.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    tokio::fs::write(&path, "manual\n").await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("hold: {e}")})),
        )
    })?;
    tracing::warn!(node = %local.node_id, "écritures rouvertes depuis la page Cluster");
    Ok(Json(json!({
        "ok": true,
        "writes_fenced": false,
        "acting_leader": false,
    })))
}

async fn cluster_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    Ok(Json(json!({
        "ok": true,
        "placement_auto": placement_auto_enabled(&state).await,
    })))
}

#[derive(Deserialize)]
struct PatchClusterSettings {
    #[serde(default)]
    placement_auto: Option<bool>,
}

async fn patch_cluster_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PatchClusterSettings>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    if body.placement_auto.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Rien à modifier (placement_auto)"})),
        ));
    }
    if let Some(v) = body.placement_auto {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "UPDATE instance_settings SET placement_auto = $1, updated_at = $2 WHERE id = 1",
        )
        .bind(if v { 1i64 } else { 0 })
        .bind(&now)
        .execute(&state.pool)
        .await
        .map_err(map_err_sql)?;
    }
    Ok(Json(json!({
        "ok": true,
        "placement_auto": placement_auto_enabled(&state).await,
    })))
}

#[derive(Deserialize)]
struct RebalanceBody {
    #[serde(default)]
    apply: bool,
}

async fn rebalance(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RebalanceBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    let nodes = state.cluster.list_nodes().await.map_err(map_err)?;
    let rows: Vec<(String, Option<String>, String)> =
        sqlx::query_as("SELECT uuid, server_id, name FROM projects ORDER BY name")
            .fetch_all(&state.pool)
            .await
            .map_err(map_err_sql)?;

    let mut counts: HashMap<String, u32> = HashMap::new();
    for (_, sid, _) in &rows {
        let key = normalize_server_id(sid.as_deref().unwrap_or(""));
        *counts.entry(key).or_insert(0) += 1;
    }

    let weights = devforge_cluster::PlacementWeights::default();
    let mut suggestions = Vec::new();
    let mut moved = 0u32;
    let now = Utc::now().to_rfc3339();

    for (uuid, sid, name) in rows {
        let from = normalize_server_id(sid.as_deref().unwrap_or(""));
        // Simuler sans ce projet pour le score cible
        *counts.entry(from.clone()).or_insert(0) =
            counts.get(&from).copied().unwrap_or(0).saturating_sub(1);
        let Some((to, score)) = devforge_cluster::pick_placement(&nodes, &counts, &weights) else {
            *counts.entry(from).or_insert(0) += 1;
            continue;
        };
        let to = normalize_server_id(&to);
        *counts.entry(to.clone()).or_insert(0) += 1;
        if to == from {
            continue;
        }
        let item = json!({
            "project_uuid": uuid,
            "name": name,
            "from": from,
            "to": to,
            "score": score,
        });
        if body.apply {
            let retired =
                match crate::project_pg::relocate_project_postgres(&state, &uuid, &from, &to).await
                {
                    Ok(instances) => instances,
                    Err(e) => {
                        suggestions.push(json!({
                            "project_uuid": uuid,
                            "name": name,
                            "from": from,
                            "to": to,
                            "score": score,
                            "error": e,
                        }));
                        continue;
                    }
                };
            sqlx::query("UPDATE projects SET server_id = $1, updated_at = $2 WHERE uuid = $3")
                .bind(&to)
                .bind(&now)
                .bind(&uuid)
                .execute(&state.pool)
                .await
                .map_err(map_err_sql)?;
            crate::project_pg::retire_postgres_sources(&state, &from, &retired).await;
            moved += 1;
            crate::dns::sync_project(&state, &uuid).await;
        }
        suggestions.push(item);
    }

    Ok(Json(json!({
        "ok": true,
        "dry_run": !body.apply,
        "moved": moved,
        "suggestions": suggestions,
    })))
}

async fn count_projects_on_node(state: &AppState, node_id: &str) -> Result<i64, sqlx::Error> {
    let key = normalize_server_id(node_id);
    let row: (i64,) = sqlx::query_as(
        r#"SELECT COUNT(*) FROM projects
           WHERE COALESCE(NULLIF(trim(COALESCE(server_id, '')), ''), 'default') = $1"#,
    )
    .bind(&key)
    .fetch_one(&state.pool)
    .await?;
    Ok(row.0)
}

async fn ensure_node_exists(
    state: &AppState,
    id: &str,
) -> Result<devforge_cluster::ClusterNode, (StatusCode, Json<Value>)> {
    state
        .cluster
        .list_nodes()
        .await
        .map_err(map_err)?
        .into_iter()
        .find(|n| n.id == id)
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({"error": format!("nœud {id} introuvable")})),
            )
        })
}

async fn reassign_all_from(
    state: &AppState,
    from_id: &str,
    target: &str,
) -> Result<u64, (StatusCode, Json<Value>)> {
    let target = normalize_server_id(target);
    let _ = ensure_node_exists(state, &target).await?;
    let from = normalize_server_id(from_id);
    if from == target {
        return Ok(0);
    }
    let node = ensure_node_exists(state, &target).await?;
    if node.drained {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("Le nœud {} est en drain", node.name)})),
        ));
    }
    let uuids: Vec<(String,)> = sqlx::query_as(
        r#"SELECT uuid FROM projects
           WHERE COALESCE(NULLIF(trim(COALESCE(server_id, '')), ''), 'default') = $1"#,
    )
    .bind(&from)
    .fetch_all(&state.pool)
    .await
    .map_err(map_err_sql)?;
    let now = Utc::now().to_rfc3339();
    let mut moved = 0u64;
    for (uuid,) in uuids {
        let retired = crate::project_pg::relocate_project_postgres(state, &uuid, &from, &target)
            .await
            .map_err(|e| {
                (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({
                        "error": format!("{uuid} : {e}"),
                        "moved": moved,
                    })),
                )
            })?;
        sqlx::query("UPDATE projects SET server_id = $1, updated_at = $2 WHERE uuid = $3")
            .bind(&target)
            .bind(&now)
            .bind(&uuid)
            .execute(&state.pool)
            .await
            .map_err(map_err_sql)?;
        crate::project_pg::retire_postgres_sources(state, &from, &retired).await;
        moved += 1;
    }
    Ok(moved)
}

async fn node_projects(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    let _ = ensure_node_exists(&state, &id).await?;
    let key = normalize_server_id(&id);
    let rows: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
        r#"SELECT uuid, name, status, server_id FROM projects
           WHERE COALESCE(NULLIF(trim(COALESCE(server_id, '')), ''), 'default') = $1
           ORDER BY name"#,
    )
    .bind(&key)
    .fetch_all(&state.pool)
    .await
    .map_err(map_err_sql)?;
    Ok(Json(json!({
        "ok": true,
        "projects": rows.into_iter().map(|(uuid, name, status, server_id)| json!({
            "uuid": uuid,
            "name": name,
            "status": status,
            "server_id": normalize_server_id(server_id.as_deref().unwrap_or("")),
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
struct ReassignBody {
    #[serde(default)]
    project_uuid: Option<String>,
    #[serde(default)]
    all: bool,
    target_node_id: String,
}

async fn reassign_projects(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ReassignBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    let _ = ensure_node_exists(&state, &id).await?;
    let target = normalize_server_id(&body.target_node_id);
    let dest = ensure_node_exists(&state, &target).await?;
    if dest.drained {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("Le nœud {} est en drain", dest.name)})),
        ));
    }
    let now = Utc::now().to_rfc3339();
    let n = if body.all {
        reassign_all_from(&state, &id, &target).await? as i64
    } else {
        let uuid = body
            .project_uuid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error": "project_uuid ou all=true requis"})),
                )
            })?;
        let from = normalize_server_id(&id);
        let retired = crate::project_pg::relocate_project_postgres(&state, uuid, &from, &target)
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, Json(json!({"error": e}))))?;
        let r = sqlx::query(
            r#"UPDATE projects SET server_id = $1, updated_at = $2
               WHERE uuid = $3
                 AND COALESCE(NULLIF(trim(COALESCE(server_id, '')), ''), 'default') = $4"#,
        )
        .bind(&target)
        .bind(&now)
        .bind(uuid)
        .bind(&from)
        .execute(&state.pool)
        .await
        .map_err(map_err_sql)?;
        if r.rows_affected() == 0 {
            return Err((
                StatusCode::NOT_FOUND,
                Json(json!({"error": "Projet introuvable sur ce nœud"})),
            ));
        }
        crate::project_pg::retire_postgres_sources(&state, &from, &retired).await;
        1
    };
    if body.all {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT uuid FROM projects WHERE updated_at = $1 AND COALESCE(NULLIF(trim(COALESCE(server_id, '')), ''), 'default') = $2",
        )
        .bind(&now)
        .bind(&target)
        .fetch_all(&state.pool)
        .await
        .unwrap_or_default();
        for (uuid,) in rows {
            crate::dns::sync_project(&state, &uuid).await;
        }
    } else if let Some(uuid) = body.project_uuid.as_deref() {
        crate::dns::sync_project(&state, uuid).await;
    }
    Ok(Json(json!({
        "ok": true,
        "moved": n,
        "hint": "Le prochain déploiement ira sur le nœud cible. Les instances PostgreSQL du projet sont copiées avant le déplacement. Les autres conteneurs déjà lancés restent où ils sont.",
    })))
}

async fn node_logs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    let node = ensure_node_exists(&state, &id).await?;
    let exec_id = if node.role == NodeRole::Leader {
        "default"
    } else {
        node.id.as_str()
    };
    let res = state
        .deploy
        .exec(exec_id, "", diagnostic_command(), 25)
        .await
        .map_err(|e| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    Ok(Json(json!({
        "ok": res.ok,
        "exit_code": res.exit_code,
        "output": res.output,
    })))
}

#[derive(Deserialize)]
struct NodeUpdateBody {
    #[serde(default)]
    target_version: Option<String>,
}

async fn worker_remote(
    state: &AppState,
    id: &str,
) -> Result<(devforge_cluster::ClusterNode, LeaderClient, String), (StatusCode, Json<Value>)> {
    let node = ensure_node_exists(state, id).await?;
    if node.role == NodeRole::Leader || node.id == "default" {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "Le leader se met à jour depuis Paramètres → Mise à jour."
            })),
        ));
    }
    let url = node.advertise_url.trim().to_string();
    if url.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "URL du nœud manquante — renseigne-la dans Infos."})),
        ));
    }
    let secret = state
        .cluster
        .store()
        .get_node_secret(&node.id)
        .await
        .map_err(map_err)?
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "Secret du nœud manquant (nœud jamais enrôlé ?)"})),
            )
        })?;
    Ok((node, LeaderClient::new(&url), secret))
}

async fn resolve_update_target(
    state: &AppState,
    requested: Option<String>,
) -> Result<String, (StatusCode, Json<Value>)> {
    if let Some(t) = requested.filter(|s| !s.trim().is_empty()) {
        return Ok(t.trim().trim_start_matches('v').to_string());
    }
    let check = state.updater.check().await.map_err(|e| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    check
        .latest
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().trim_start_matches('v').to_string())
        .ok_or_else(|| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": "Impossible de déterminer la version cible."})),
            )
        })
}

/// Les workers déjà en ligne (image ≤ 2.0.113) cherchent le conteneur `devforge`.
/// Le bootstrap les a nommés `devforge-worker`. On renomme avant de lancer la MAJ.
async fn prepare_worker_update(
    client: &LeaderClient,
    secret: &str,
    name: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    match client.exec(secret, align_self_container_script(), 40).await {
        Ok(r) if r.ok => {
            tracing::info!(node = %name, output = %r.output.trim(), "conteneur worker aligné");
            Ok(())
        }
        Ok(r) => Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": format!(
                    "{name} : impossible d’aligner le conteneur — {}",
                    r.output.trim()
                )
            })),
        )),
        Err(e) => {
            let msg = e.to_string();
            if msg.contains("404") {
                return Ok(());
            }
            Err((
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": format!("{name} : {msg}")})),
            ))
        }
    }
}

fn note_container_update(node_id: &str) {
    if let Ok(mut guard) = CONTAINER_UPDATE_AT.lock() {
        guard.insert(node_id.to_string(), Instant::now());
    }
}

fn note_launch(node_id: &str, state: RemoteLaunch) {
    if let Ok(mut guard) = REMOTE_LAUNCH.lock() {
        guard.insert(
            node_id.to_string(),
            RemoteLaunchNote {
                at: Instant::now(),
                state,
            },
        );
    }
}

fn remote_launch(node_id: &str) -> Option<RemoteLaunch> {
    let mut guard = REMOTE_LAUNCH.lock().ok()?;
    let at = guard.get(node_id)?.at;
    if at.elapsed() >= Duration::from_secs(20 * 60) {
        guard.remove(node_id);
        return None;
    }
    Some(match &guard.get(node_id)?.state {
        RemoteLaunch::Pending => RemoteLaunch::Pending,
        RemoteLaunch::Failed(msg) => RemoteLaunch::Failed(msg.clone()),
    })
}

fn clear_launch(node_id: &str) {
    if let Ok(mut guard) = REMOTE_LAUNCH.lock() {
        guard.remove(node_id);
    }
}

/// Répond tout de suite au navigateur. Le pull Docker reste sur le worker.
fn spawn_worker_update(
    node_id: String,
    client: LeaderClient,
    secret: String,
    name: String,
    target: String,
) {
    note_container_update(&node_id);
    note_launch(&node_id, RemoteLaunch::Pending);
    tokio::spawn(async move {
        match launch_worker_update(&client, &secret, &name, &target).await {
            Ok(WorkerUpdateLaunch::StartedContainer) => {
                note_container_update(&node_id);
                clear_launch(&node_id);
                tracing::info!(node = %name, target = %target, "MAJ worker lancée");
            }
            Ok(WorkerUpdateLaunch::StartedInstaller) | Ok(WorkerUpdateLaunch::Already(_)) => {
                clear_launch(&node_id);
                tracing::info!(node = %name, target = %target, "MAJ worker partie");
            }
            Err(msg) => {
                tracing::warn!(node = %name, error = %msg, "MAJ worker");
                note_launch(&node_id, RemoteLaunch::Failed(msg));
            }
        }
    });
}

fn container_update_recent(node_id: &str) -> bool {
    CONTAINER_UPDATE_AT
        .lock()
        .ok()
        .and_then(|guard| guard.get(node_id).copied())
        .is_some_and(|t| t.elapsed() < Duration::from_secs(20 * 60))
}

/// Fichier écrit par le helper détaché (`running`, `ok`, `fail …`).
async fn container_update_marker(client: &LeaderClient, secret: &str) -> Option<String> {
    let r = client
        .exec(
            secret,
            "cat /data/devforge-container-update.status 2>/dev/null || true",
            8,
        )
        .await
        .ok()?;
    let line = r.output.lines().next()?.trim().to_string();
    if line.is_empty() {
        None
    } else {
        Some(line)
    }
}

/// Le poll UI lit le job du worker. Pendant un pull lancé par le leader, un
/// échec d’installeur encore en mémoire (release vide) n’est plus le résultat.
fn mask_stale_installer_failure(node_id: &str, data: &mut Value) {
    if !container_update_recent(node_id) {
        return;
    }
    if data.get("status").and_then(|s| s.as_str()) != Some("failed") {
        return;
    }
    if let Some(obj) = data.as_object_mut() {
        obj.insert("status".into(), json!("running"));
        obj.insert("message".into(), json!("Pull de l’image Docker en cours…"));
    }
}

enum WorkerUpdateLaunch {
    StartedContainer,
    StartedInstaller,
    Already(String),
}

/// Docker/compose : `docker pull` / `compose pull` via `/internal/exec`.
/// Sans Docker (Windows, Flatpak) : l’installeur du worker.
async fn launch_worker_update(
    client: &LeaderClient,
    secret: &str,
    name: &str,
    target: &str,
) -> Result<WorkerUpdateLaunch, String> {
    if let Err((_, Json(err))) = prepare_worker_update(client, secret, name).await {
        let msg = err
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("alignement conteneur");
        return Err(msg.to_string());
    }
    let script = devforge_update::remote_container_update_script(target);
    // Le pull est détaché dans le script. Rester sous le délai Cloudflare (~100 s).
    match client.exec(secret, &script, 40).await {
        Ok(r) => match devforge_update::interpret_remote_container_update(&r.output, r.ok) {
            devforge_update::RemoteContainerUpdate::NotContainer => {}
            devforge_update::RemoteContainerUpdate::Already => {
                return Ok(WorkerUpdateLaunch::Already(format!(
                    "{name} est déjà sur l’image {target}"
                )));
            }
            devforge_update::RemoteContainerUpdate::Started => {
                return Ok(WorkerUpdateLaunch::StartedContainer);
            }
            devforge_update::RemoteContainerUpdate::Failed(detail) => {
                return Err(format!("{name} : {detail}"));
            }
        },
        Err(e) => {
            let msg = e.to_string();
            if !msg.contains("404") {
                return Err(format!("{name} : {msg}"));
            }
        }
    }
    match client.node_update_start(secret, Some(target)).await {
        Ok(_) => Ok(WorkerUpdateLaunch::StartedInstaller),
        Err(e) => {
            let msg = e.to_string();
            if msg.contains("Déjà à jour") {
                return Ok(WorkerUpdateLaunch::Already(msg));
            }
            if msg.contains("404") {
                Err(format!(
                    "{name} : ce nœud n’a pas encore l’API de MAJ distante (version trop ancienne). Fais une première mise à jour locale sur le worker, ensuite le leader pourra piloter les suivantes."
                ))
            } else {
                Err(format!("{name} : {msg}"))
            }
        }
    }
}

async fn node_update_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<NodeUpdateBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    let target = resolve_update_target(&state, body.target_version).await?;
    let (node, client, secret) = worker_remote(&state, &id).await?;
    let current = node.metrics.software_version.clone().unwrap_or_default();
    if !current.is_empty() && !devforge_update::version_gt(&target, &current) {
        return Ok(Json(json!({
            "ok": true,
            "skipped": true,
            "node_id": node.id,
            "version": current,
            "target_version": target,
            "message": format!("{} est déjà en {}", node.name, current),
        })));
    }
    let node_id = node.id.clone();
    let node_name = node.name.clone();
    spawn_worker_update(node_id.clone(), client, secret, node_name, target.clone());
    Ok(Json(json!({
        "ok": true,
        "accepted": true,
        "node_id": node_id,
        "target_version": target,
        "message": format!(
            "Mise à jour de {} vers {target} lancée. Le pull continue sur le nœud.",
            node.name
        ),
    })))
}

async fn node_update_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    let (node, client, secret) = worker_remote(&state, &id).await?;
    if let Some(RemoteLaunch::Failed(msg)) = remote_launch(&node.id) {
        return Ok(Json(json!({
            "ok": true,
            "reachable": true,
            "node_id": node.id,
            "version": node.metrics.software_version,
            "data": {
                "status": "failed",
                "message": msg,
            },
        })));
    }
    if matches!(remote_launch(&node.id), Some(RemoteLaunch::Pending)) {
        return Ok(Json(json!({
            "ok": true,
            "reachable": true,
            "node_id": node.id,
            "version": node.metrics.software_version,
            "data": {
                "status": "running",
                "message": "Le leader contacte le nœud…",
            },
        })));
    }
    match client.node_update_status(&secret).await {
        Ok(data) => {
            let mut job = data.get("data").cloned().unwrap_or(Value::Null);
            if container_update_recent(&node.id) {
                if let Some(marker) = container_update_marker(&client, &secret).await {
                    if let Some(detail) = marker.strip_prefix("fail") {
                        job = json!({
                            "status": "failed",
                            "message": format!("Mise à jour Docker : {}", detail.trim()),
                        });
                    } else if marker.starts_with("running") {
                        job = json!({
                            "status": "running",
                            "message": "Pull de l’image Docker en cours…",
                        });
                    } else {
                        mask_stale_installer_failure(&node.id, &mut job);
                    }
                } else {
                    mask_stale_installer_failure(&node.id, &mut job);
                }
            }
            Ok(Json(json!({
                "ok": true,
                "reachable": true,
                "node_id": node.id,
                "version": data.get("version").cloned().unwrap_or(Value::Null),
                "data": job,
            })))
        }
        Err(_) => Ok(Json(json!({
            "ok": true,
            "reachable": false,
            "node_id": node.id,
            "version": node.metrics.software_version,
            "data": {
                "status": "restarting",
                "message": "Nœud injoignable — redémarrage probable.",
            },
        }))),
    }
}

pub async fn push_worker_updates(
    state: &AppState,
    target: &str,
) -> Result<Vec<Value>, devforge_shared::DevForgeError> {
    let nodes = state.cluster.list_nodes().await?;
    let mut results = Vec::new();
    for node in nodes {
        if node.role == NodeRole::Leader || node.id == "default" {
            continue;
        }
        if node.status != devforge_cluster::NodeStatus::Online {
            results.push(json!({
                "id": node.id,
                "name": node.name,
                "ok": false,
                "skipped": true,
                "error": "hors ligne",
            }));
            continue;
        }
        let current = node.metrics.software_version.clone().unwrap_or_default();
        if !current.is_empty() && !devforge_update::version_gt(&target, &current) {
            results.push(json!({
                "id": node.id,
                "name": node.name,
                "ok": true,
                "skipped": true,
                "version": current,
            }));
            continue;
        }
        if matches!(remote_launch(&node.id), Some(RemoteLaunch::Pending)) {
            results.push(json!({
                "id": node.id,
                "name": node.name,
                "ok": true,
                "skipped": true,
                "message": "mise à jour déjà lancée",
            }));
            continue;
        }
        match worker_remote(state, &node.id).await {
            Ok((_, client, secret)) => {
                let id = node.id.clone();
                let name = node.name.clone();
                spawn_worker_update(id.clone(), client, secret, name, target.to_string());
                results.push(json!({
                    "id": id,
                    "name": node.name,
                    "ok": true,
                }));
            }
            Err((_, Json(err))) => results.push(json!({
                "id": node.id,
                "name": node.name,
                "ok": false,
                "error": err.get("error").and_then(|v| v.as_str()).unwrap_or("erreur"),
            })),
        }
    }
    Ok(results)
}

async fn update_workers(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<NodeUpdateBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_admin(&state, &headers).await?;
    let target = resolve_update_target(&state, body.target_version).await?;
    let results = push_worker_updates(&state, &target)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({
        "ok": true,
        "target_version": target,
        "results": results,
    })))
}

fn cluster_auth_ok(local: &LocalClusterState, provided: &str) -> bool {
    if provided.is_empty() {
        return false;
    }
    if !local.node_secret.is_empty() && provided == local.node_secret {
        return true;
    }
    if !local.failover_secret.is_empty() && provided == local.failover_secret {
        return true;
    }
    false
}

async fn cluster_snapshot(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Vec<u8>, (StatusCode, Json<Value>)> {
    let local = state.cluster.local().await.map_err(map_err)?;
    let secret = bearer(&headers).unwrap_or_default();
    if !cluster_auth_ok(&local, &secret) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "secret invalide"})),
        ));
    }
    let path = devforge_cluster::snapshot_path();
    if !path.is_file() {
        let _ = refresh_cluster_snapshot(&state).await;
    }
    let bytes = tokio::fs::read(&path).await.map_err(|e| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error": format!("snapshot: {e}")})),
        )
    })?;
    if bytes.len() < 100 || !crate::control_pg::snapshot_is_postgres(&bytes) {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "snapshot indisponible"})),
        ));
    }
    Ok(bytes)
}

async fn accept_cluster_snapshot(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut local = state.cluster.local().await.map_err(map_err)?;
    let secret = bearer(&headers).unwrap_or_default();
    if !cluster_auth_ok(&local, &secret) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "secret invalide"})),
        ));
    }
    if local.role != NodeRole::Worker {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error": "seul un worker reçoit le journal"})),
        ));
    }
    if body.len() < 100 || !crate::control_pg::snapshot_is_postgres(&body) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "snapshot Postgres invalide"})),
        ));
    }
    let dest = devforge_cluster::snapshot_path();
    if let Some(parent) = dest.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    let tmp = dest.with_extension("db.partial");
    tokio::fs::write(&tmp, &body).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("écriture snapshot: {e}")})),
        )
    })?;
    tokio::fs::rename(&tmp, &dest).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("renommage snapshot: {e}")})),
        )
    })?;
    let gen = headers
        .get("x-devforge-generation")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    if gen > local.snapshot_generation {
        local.snapshot_generation = gen;
        state.cluster.set_local(&local).await.map_err(map_err)?;
    }
    Ok(Json(json!({
        "ok": true,
        "generation": local.snapshot_generation,
    })))
}

/// Après une écriture réussie, copie le SQLite sur un worker avant de répondre.
pub async fn replicate_writes(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let mut res = next.run(req).await;
    if matches!(
        method,
        Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
    ) || !res.status().is_success()
        || skip_replication(&path)
    {
        return res;
    }
    let durability = replicate_to_one_peer(&state).await;
    if let Ok(value) = HeaderValue::from_str(durability) {
        res.headers_mut().insert("x-devforge-durability", value);
    }
    res
}

fn skip_replication(path: &str) -> bool {
    matches!(
        path,
        "/api/v1/cluster/heartbeat"
            | "/internal/cluster-snapshot"
            | "/internal/failover/demote"
            | "/internal/failover/quiesce"
            | "/internal/failover/resume"
            | "/internal/failover/status"
            | "/internal/exec"
            | "/internal/host"
            | "/internal/update/start"
            | "/internal/update/status"
            | "/api/v1/cluster/reopen-writes"
    )
}

fn replicate_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

async fn replicate_to_one_peer(state: &AppState) -> &'static str {
    let _guard = replicate_lock().lock().await;
    let local = match state.cluster.local().await {
        Ok(l) => l,
        Err(_) => return "local",
    };
    if local.writes_fenced || local.failover_secret.is_empty() {
        return "local";
    }
    if crate::control_pg::wait_replica(Duration::from_secs(3)).await {
        return "replicated";
    }
    let nodes = match state.cluster.list_nodes().await {
        Ok(n) => n,
        Err(_) => return "local",
    };
    let peers = devforge_cluster::replication_peers(&nodes, &local.node_id);
    if peers.is_empty() {
        return "local";
    }
    if write_cluster_snapshot(state).await.is_err() {
        return "local";
    }
    let local = match state.cluster.local().await {
        Ok(l) => l,
        Err(_) => return "local",
    };
    let bytes = match tokio::fs::read(devforge_cluster::snapshot_path()).await {
        Ok(b) => b,
        Err(_) => return "local",
    };
    for peer in peers {
        let client = LeaderClient::new(&peer.advertise_url);
        if client
            .push_snapshot(&local.failover_secret, local.snapshot_generation, &bytes)
            .await
            .is_ok()
        {
            tracing::info!(peer = %peer.id, generation = local.snapshot_generation, "journal copié");
            return "replicated";
        }
    }
    tracing::warn!("aucun worker n’a reçu le journal — écriture locale seulement");
    "local"
}

pub async fn refresh_cluster_snapshot(state: &AppState) -> Result<(), (StatusCode, Json<Value>)> {
    let _guard = replicate_lock().lock().await;
    write_cluster_snapshot(state).await
}

async fn write_cluster_snapshot(state: &AppState) -> Result<(), (StatusCode, Json<Value>)> {
    let bytes = crate::control_pg::dump_snapshot()
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))))?;
    let dest = devforge_cluster::snapshot_path();
    if let Some(parent) = dest.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    let tmp = dest.with_extension("db.partial");
    tokio::fs::write(&tmp, &bytes).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("écriture snapshot: {e}")})),
        )
    })?;
    tokio::fs::rename(&tmp, &dest).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("renommage snapshot: {e}")})),
        )
    })?;
    let mut local = state.cluster.local().await.map_err(map_err)?;
    local.snapshot_generation = local.snapshot_generation.saturating_add(1);
    state.cluster.set_local(&local).await.map_err(map_err)?;
    Ok(())
}

pub fn spawn_snapshot_loop(state: AppState) {
    tokio::spawn(async move {
        loop {
            crate::control_pg::tune_durability().await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
    tokio::spawn(async move {
        loop {
            if let Err((_, Json(err))) = refresh_cluster_snapshot(&state).await {
                tracing::warn!(
                    error = %err.get("error").and_then(|v| v.as_str()).unwrap_or("snapshot"),
                    "rafraîchissement snapshot cluster"
                );
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    });
}

async fn failover_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let local = state.cluster.local().await.map_err(map_err)?;
    let secret = bearer(&headers).unwrap_or_default();
    if !cluster_auth_ok(&local, &secret) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "secret invalide"})),
        ));
    }
    Ok(Json(json!({
        "ok": true,
        "role": local.role,
        "acting_leader": local.acting_leader,
        "leader_term": local.leader_term,
        "node_id": local.node_id,
        "advertise_url": local.advertise_url,
        "preferred_leader_id": local.preferred_leader_id,
        "preferred_leader_url": local.preferred_leader_url,
        "generation": local.snapshot_generation,
    })))
}

#[derive(Deserialize)]
struct DemoteBody {
    #[serde(default)]
    preferred_leader_url: String,
}

async fn failover_quiesce(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut local = state.cluster.local().await.map_err(map_err)?;
    let secret = bearer(&headers).unwrap_or_default();
    if !cluster_auth_ok(&local, &secret) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "secret invalide"})),
        ));
    }
    if !local.acting_leader && local.role != NodeRole::Leader {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error": "pas le control plane"})),
        ));
    }
    crate::control_pg::quiesce_for_clone()
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))))?;
    local.writes_fenced = true;
    state.cluster.set_local(&local).await.map_err(map_err)?;
    let st = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(120)).await;
        let Ok(mut current) = st.cluster.local().await else {
            return;
        };
        if current.writes_fenced && current.acting_leader {
            let _ = crate::control_pg::resume_after_clone().await;
            current.writes_fenced = false;
            let _ = st.cluster.set_local(&current).await;
            tracing::warn!("quiesce expiré, écritures rouvertes");
        }
    });
    let ad = crate::control_pg::replication_advertisement(&local.advertise_url, &local.leader_url);
    Ok(Json(json!({
        "ok": true,
        "repl_host": ad.as_ref().map(|a| a.host.clone()).unwrap_or_default(),
        "repl_port": ad.as_ref().map(|a| a.port).unwrap_or(0),
        "repl_password": ad.as_ref().map(|a| a.password.clone()).unwrap_or_default(),
    })))
}

async fn failover_resume(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut local = state.cluster.local().await.map_err(map_err)?;
    let secret = bearer(&headers).unwrap_or_default();
    if !cluster_auth_ok(&local, &secret) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "secret invalide"})),
        ));
    }
    let _ = crate::control_pg::resume_after_clone().await;
    local.writes_fenced = false;
    state.cluster.set_local(&local).await.map_err(map_err)?;
    Ok(Json(json!({"ok": true})))
}

async fn failover_demote(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<DemoteBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut local = state.cluster.local().await.map_err(map_err)?;
    let secret = bearer(&headers).unwrap_or_default();
    if !cluster_auth_ok(&local, &secret) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "secret invalide"})),
        ));
    }
    if !local.acting_leader {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "pas un leader intérimaire"})),
        ));
    }
    let url = body.preferred_leader_url.trim().trim_end_matches('/');
    if !url.is_empty() {
        local.leader_url = url.into();
        local.preferred_leader_url = url.into();
    }
    local.role = NodeRole::Worker;
    local.acting_leader = false;
    local.writes_fenced = false;
    state.cluster.set_local(&local).await.map_err(map_err)?;
    if let Ok(json) = serde_json::to_string_pretty(&local) {
        let _ = tokio::fs::write(devforge_cluster::failover_identity_path(), json).await;
    }
    let st = state.clone();
    tokio::spawn(async move {
        // Rendre les hostnames basculés au leader d'origine avant de redémarrer.
        let _ =
            tokio::time::timeout(Duration::from_secs(30), crate::dns_failover::restore(&st)).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        devforge_cluster::restart_current_process();
    });
    Ok(Json(json!({"ok": true, "role": "worker"})))
}
