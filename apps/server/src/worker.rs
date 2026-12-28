//! Worker boot: pending join file, heartbeat, /internal/exec, UI statut.

use axum::{
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use devforge_cluster::{
    clear_pending_join, collect_node_metrics, load_pending_join, ExecBody, JoinRequest,
    LeaderClient, LocalClusterState, NodeRole,
};
use devforge_deploy::{LocalShellExecutor, RemoteExecutor};
use serde::Deserialize;
use serde_json::{json, Value};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::state::AppState;

/// Hôte de réplication du control plane.
///
/// Un leader derrière un tunnel Cloudflare annonce son domaine public : le port 5433
/// n'y est pas joignable. Si le worker parle au leader par une adresse LAN (IP
/// littérale, `.local`, `.lan`, `.home.arpa`, `.internal`), on réplique vers cet hôte.
/// Sinon on garde l'hôte annoncé par le leader.
pub(crate) fn pick_repl_host(leader_url: &str, advertised: &str) -> String {
    if let Some(host) = crate::control_pg::advertise_host(leader_url) {
        if is_lan_host(&host) {
            return host;
        }
    }
    advertised.trim().to_string()
}

fn is_lan_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    if let Ok(ip) = h.parse::<std::net::IpAddr>() {
        return !ip.is_loopback() && !ip.is_unspecified();
    }
    [".local", ".lan", ".home.arpa", ".internal"]
        .iter()
        .any(|suffix| h.ends_with(suffix))
}

fn spawn_standby_sync(host: String, port: u16, password: String) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    tokio::spawn(async move {
        if let Err(e) = crate::control_pg::ensure_standby(&host, port, &password).await {
            tracing::warn!(error = %e, "réplique control plane");
        }
        BUSY.store(false, Ordering::Release);
    });
}

pub async fn consume_pending_join(state: &AppState) -> Result<(), Box<dyn std::error::Error>> {
    let local = state.cluster.local().await?;
    if local.role == NodeRole::Worker && !local.node_secret.is_empty() {
        return Ok(());
    }
    let Some(pending) = load_pending_join().await? else {
        return Ok(());
    };
    tracing::info!(leader = %pending.leader_url, "cluster pending join trouvé");
    let client = LeaderClient::new(&pending.leader_url);
    let joined = client
        .join(&JoinRequest {
            token: pending.token,
            name: pending.name.clone(),
            advertise_url: pending.advertise_url.clone(),
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            capabilities: vec!["docker".into()],
            ..Default::default()
        })
        .await?;
    state
        .cluster
        .set_local(&LocalClusterState {
            role: NodeRole::Worker,
            leader_url: joined.leader_url.clone(),
            node_id: joined.node.id,
            node_secret: joined.secret,
            node_name: pending.name,
            advertise_url: pending.advertise_url,
            preferred_leader_id: devforge_cluster::LEADER_NODE_ID.into(),
            preferred_leader_url: joined.leader_url,
            ..Default::default()
        })
        .await?;
    let _ = clear_pending_join().await;
    tracing::info!("nœud worker enregistré auprès du leader");
    Ok(())
}

pub async fn maybe_start_heartbeat(state: &AppState) {
    if let Ok(local) = state.cluster.local().await {
        if local.role == NodeRole::Worker && !local.node_secret.is_empty() {
            spawn_worker_loop(state.clone());
            tokio::spawn(async {
                let _ = LocalShellExecutor
                    .exec(
                        "default",
                        "/",
                        r#"ids=$(docker ps -aq --filter label=devforge.placeholder=traefik 2>/dev/null || true)
if [ -n "$ids" ]; then docker rm -f $ids >/dev/null 2>&1 || true; fi"#,
                        20,
                    )
                    .await;
            });
        }
    }
}

pub fn worker_router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/health", get(worker_health))
        .route("/api/v1/bootstrap", get(worker_bootstrap))
        .route(
            "/api/v1/cluster/local",
            get(worker_local).patch(worker_local_patch),
        )
        .route("/api/v1/cluster/local/reset", post(worker_local_reset))
        .route("/api/v1/update/check", get(worker_update_check))
        .route("/api/v1/update/status", get(worker_update_status))
        .route("/api/v1/update/start", post(worker_update_start))
        .route("/internal/exec", post(internal_exec))
        .route("/internal/host", post(internal_host))
        .route("/internal/update/status", get(internal_update_status))
        .route("/internal/update/start", post(internal_update_start))
        .merge(crate::cluster_routes::internal_cluster_routes())
        .with_state(state)
}

pub fn exec_route() -> Router<AppState> {
    Router::new()
        .route("/internal/exec", post(internal_exec))
        .route("/internal/host", post(internal_host))
        .route("/internal/update/status", get(internal_update_status))
        .route("/internal/update/start", post(internal_update_start))
        .merge(crate::cluster_routes::internal_cluster_routes())
}

async fn worker_health(State(state): State<AppState>) -> Json<Value> {
    let local = state.cluster.local().await.ok();
    Json(json!({
        "ok": true,
        "service": "devforge-worker",
        "version": state.updater.current_version(),
        "role": local.as_ref().map(|l| l.role).unwrap_or(NodeRole::Worker),
        "node_id": local.as_ref().map(|l| l.node_id.clone()),
        "leader_url": local.as_ref().map(|l| l.leader_url.clone()),
    }))
}

async fn worker_bootstrap(State(state): State<AppState>) -> Json<Value> {
    let local = state.cluster.local().await.ok();
    Json(json!({
        "ok": true,
        "needs_setup": false,
        "authenticated": false,
        "onboarding": { "required": false, "steps": {} },
        "settings": {
            "instance_name": local.as_ref().map(|l| l.node_name.clone()).unwrap_or_default(),
            "instance_url": "",
            "wildcard_domain": "",
            "github_connected": false,
            "ssh_host": "",
            "ssh_user": "",
        },
        "cluster": local.as_ref().map(|l| json!({
            "role": l.role,
            "leader_url": l.leader_url,
            "node_id": l.node_id,
            "node_name": l.node_name,
            "joined": is_worker_role(l),
            "version": state.updater.current_version(),
        })),
    }))
}

async fn worker_local(State(state): State<AppState>) -> Json<Value> {
    let local = state.cluster.local().await.unwrap_or_default();
    Json(local_status_value(&local, state.updater.current_version()))
}

#[derive(Deserialize)]
struct WorkerLocalPatch {
    #[serde(default)]
    leader_url: Option<String>,
    #[serde(default)]
    advertise_url: Option<String>,
}

async fn worker_local_patch(
    State(state): State<AppState>,
    Json(body): Json<WorkerLocalPatch>,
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
        .map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    let cluster = state.cluster.clone();
    tokio::spawn(async move {
        for attempt in 0..6u32 {
            if crate::cluster_routes::send_heartbeat(&cluster, true).await {
                break;
            }
            if attempt + 1 < 6 {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        }
    });
    Ok(Json(json!({
        "ok": true,
        "role": local.role,
        "leader_url": local.leader_url,
        "advertise_url": local.advertise_url,
        "node_id": local.node_id,
        "node_name": local.node_name,
    })))
}

/// Quitte le cluster : efface l’identité worker et redémarre en instance neuve (onboarding / rejoin).
async fn worker_local_reset(
    State(state): State<AppState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let local = state.cluster.local().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    if !is_worker_role(&local) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Réinitialisation réservée à un nœud worker"})),
        ));
    }
    tracing::warn!(
        node = %local.node_id,
        name = %local.node_name,
        "réinitialisation worker — identité effacée, redémarrage"
    );
    state
        .cluster
        .set_local(&LocalClusterState::default())
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    let _ = clear_pending_join().await;
    for path in [
        devforge_cluster::roster_path(),
        devforge_cluster::snapshot_path(),
        devforge_cluster::promote_flag_path(),
        devforge_cluster::reclaim_flag_path(),
        devforge_cluster::failover_identity_path(),
    ] {
        if path.is_file() {
            let _ = tokio::fs::remove_file(&path).await;
        }
    }
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        devforge_cluster::restart_current_process();
    });
    Ok(Json(json!({
        "ok": true,
        "restarting": true,
        "message": "Identité worker effacée — redémarrage en cours.",
    })))
}

pub async fn internal_exec(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ExecBody>,
) -> Result<Json<devforge_deploy::ExecResult>, (StatusCode, Json<Value>)> {
    let local = state.cluster.local().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    if local.role != NodeRole::Worker || local.node_secret.is_empty() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "pas un nœud worker"})),
        ));
    }
    let provided = crate::auth_routes::bearer_from(&headers).unwrap_or_default();
    if provided != local.node_secret {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "secret nœud invalide"})),
        ));
    }
    if body.command.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "command requise"})),
        ));
    }
    let timeout = if body.timeout_secs == 0 {
        120
    } else {
        body.timeout_secs
    };
    let result = LocalShellExecutor
        .exec("default", &body.workdir, &body.command, timeout)
        .await
        .map_err(|e| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    Ok(Json(result))
}

/// Relais vers l'agent hôte de CETTE machine. Même secret de nœud que `/internal/exec`.
/// Le jeton de l'agent hôte ne quitte pas la machine.
pub async fn internal_host(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(op): Json<devforge_host::HostOp>,
) -> Result<Json<devforge_host::HostReply>, (StatusCode, Json<Value>)> {
    let local = state.cluster.local().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    if local.role != NodeRole::Worker || local.node_secret.is_empty() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "pas un nœud worker"})),
        ));
    }
    let provided = crate::auth_routes::bearer_from(&headers).unwrap_or_default();
    if provided != local.node_secret {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "secret nœud invalide"})),
        ));
    }
    match crate::host_access::run_local(&op).await {
        Ok(reply) => Ok(Json(reply)),
        Err(e) => Err((StatusCode::BAD_GATEWAY, Json(json!({"error": e})))),
    }
}

async fn require_node_secret(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<LocalClusterState, (StatusCode, Json<Value>)> {
    let local = state.cluster.local().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    if local.node_secret.is_empty() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "secret nœud absent"})),
        ));
    }
    let provided = crate::auth_routes::bearer_from(headers).unwrap_or_default();
    if provided != local.node_secret {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "secret nœud invalide"})),
        ));
    }
    Ok(local)
}

async fn internal_update_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let _ = require_node_secret(&state, &headers).await?;
    Ok(Json(json!({
        "ok": true,
        "data": state.updater.current_job().await,
        "version": state.updater.current_version(),
        "mode": state.updater.config().mode.as_str(),
    })))
}

#[derive(Deserialize)]
struct InternalUpdateStart {
    #[serde(default)]
    target_version: Option<String>,
}

async fn internal_update_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<InternalUpdateStart>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let _ = require_node_secret(&state, &headers).await?;
    let job = state
        .updater
        .start(body.target_version)
        .await
        .map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    Ok(Json(json!({
        "ok": true,
        "data": job,
    })))
}

/// Mise à jour de ce processus worker (Compose pull si le nœud tourne via
/// deploy/usb, sinon l’installateur local). Pas de secret : l’UI worker n’a pas de session.
async fn worker_update_check(
    State(state): State<AppState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let check = state.updater.check().await.map_err(|e| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    Ok(Json(json!({
        "data": check,
        "job": state.updater.current_job().await,
    })))
}

async fn worker_update_status(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "data": state.updater.current_job().await,
        "version": state.updater.current_version(),
        "mode": state.updater.config().mode.as_str(),
    }))
}

async fn worker_update_start(
    State(state): State<AppState>,
    Json(body): Json<InternalUpdateStart>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let job = state
        .updater
        .start(body.target_version)
        .await
        .map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    Ok(Json(json!({
        "ok": true,
        "data": job,
    })))
}

pub fn with_static_fallback(app: Router) -> Router {
    match crate::paths::web_dir() {
        Some(root) => crate::static_web::with_static_dir(app, &root),
        None => app,
    }
}

pub fn is_worker_role(local: &LocalClusterState) -> bool {
    local.role == NodeRole::Worker && !local.node_secret.is_empty()
}

#[derive(Clone, Debug)]
struct LeaderLinkState {
    state: &'static str,
    checked_at: Option<String>,
    detail: Option<String>,
}

static LEADER_LINK: Mutex<LeaderLinkState> = Mutex::new(LeaderLinkState {
    state: "unknown",
    checked_at: None,
    detail: None,
});

#[derive(Clone, Debug)]
struct LeaderLinkView {
    pub state: &'static str,
    pub checked_at: Option<String>,
    pub detail: Option<String>,
}

impl LeaderLinkView {
    fn unknown() -> Self {
        Self {
            state: "unknown",
            checked_at: None,
            detail: None,
        }
    }
}

fn note_leader_link(ok: bool, detail: Option<String>) {
    let detail = detail.map(|raw| {
        let mut s = raw.replace(['\n', '\r'], " ");
        if s.chars().count() > 180 {
            s = s.chars().take(180).collect();
        }
        s
    });
    let Ok(mut guard) = LEADER_LINK.lock() else {
        return;
    };
    guard.state = if ok { "ok" } else { "down" };
    guard.checked_at = Some(chrono::Utc::now().to_rfc3339());
    guard.detail = if ok { None } else { detail };
}

fn leader_link_view() -> LeaderLinkView {
    LEADER_LINK
        .lock()
        .map(|guard| LeaderLinkView {
            state: guard.state,
            checked_at: guard.checked_at.clone(),
            detail: guard.detail.clone(),
        })
        .unwrap_or_else(|_| LeaderLinkView::unknown())
}

struct Workload {
    name: String,
    status: String,
    state: String,
    kind: &'static str,
}

fn workload_kind(name: &str) -> &'static str {
    if name.starts_with("df-dev-") {
        "preview"
    } else if name.starts_with("df-") {
        "app"
    } else if name == "devforge-traefik" || name.starts_with("devforge-traefik-") {
        "proxy"
    } else {
        "other"
    }
}

fn workload_visible(name: &str) -> bool {
    name.starts_with("df-") || name == "devforge-traefik" || name.starts_with("devforge-traefik-")
}

fn parse_workload_line(line: &str) -> Option<Workload> {
    let mut parts = line.splitn(3, '\t');
    let name = parts.next()?.trim();
    if name.is_empty() || !workload_visible(name) {
        return None;
    }
    let status = parts.next().unwrap_or("").trim().to_string();
    let state = parts.next().unwrap_or("").trim().to_string();
    Some(Workload {
        kind: workload_kind(name),
        name: name.to_string(),
        status,
        state,
    })
}

fn list_local_workloads() -> Vec<Workload> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let out = std::process::Command::new("docker")
            .args([
                "ps",
                "-a",
                "--format",
                "{{.Names}}\t{{.Status}}\t{{.State}}",
            ])
            .output();
        let _ = tx.send(out);
    });
    let Ok(Ok(out)) = rx.recv_timeout(std::time::Duration::from_secs(2)) else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(parse_workload_line)
        .take(40)
        .collect()
}

/// État public du nœud. Jamais le secret. Les charges ne sont listées qu’une fois le join fait.
fn local_public_json(
    local: &LocalClusterState,
    version: &str,
    metrics: &devforge_cluster::NodeMetrics,
    link: &LeaderLinkView,
    workloads: &[Workload],
) -> Value {
    let joined = is_worker_role(local);
    let link_state = if joined { link.state } else { "unknown" };
    let checked_at = if joined {
        link.checked_at.clone()
    } else {
        None
    };
    let detail = if joined { link.detail.clone() } else { None };
    let workload_json: Vec<Value> = if joined {
        workloads
            .iter()
            .map(|w| {
                json!({
                    "name": w.name,
                    "status": w.status,
                    "state": w.state,
                    "kind": w.kind,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    json!({
        "ok": true,
        "joined": joined,
        "role": local.role,
        "leader_url": local.leader_url,
        "advertise_url": local.advertise_url,
        "node_id": local.node_id,
        "node_name": local.node_name,
        "version": version,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "hostname": devforge_cluster::machine_hostname(),
        "metrics": metrics,
        "link": {
            "state": link_state,
            "checked_at": checked_at,
            "detail": detail,
        },
        "workloads": workload_json,
    })
}

pub fn local_status_value(local: &LocalClusterState, version: &str) -> Value {
    let joined = is_worker_role(local);
    let link = if joined {
        leader_link_view()
    } else {
        LeaderLinkView::unknown()
    };
    let workloads = if joined {
        list_local_workloads()
    } else {
        Vec::new()
    };
    local_public_json(local, version, &collect_node_metrics(), &link, &workloads)
}

pub async fn apply_promote_flag(state: &AppState) {
    let flag = devforge_cluster::promote_flag_path();
    if !flag.is_file() {
        return;
    }
    let ident = tokio::fs::read_to_string(devforge_cluster::failover_identity_path())
        .await
        .ok()
        .and_then(|s| serde_json::from_str::<LocalClusterState>(&s).ok());
    let Some(ident) = ident else {
        let _ = tokio::fs::remove_file(&flag).await;
        return;
    };
    let mut local = ident;
    local.role = NodeRole::Leader;
    local.acting_leader = true;
    local.writes_fenced = false;
    local.leader_term = local.leader_term.saturating_add(1).max(1);
    local.leader_url = local.advertise_url.clone();
    if let Err(e) = state.cluster.set_local(&local).await {
        tracing::error!(error = %e, "échec promotion intérim");
        return;
    }
    if let Ok(json) = serde_json::to_string_pretty(&local) {
        let _ = tokio::fs::write(devforge_cluster::failover_identity_path(), json).await;
    }
    let _ = tokio::fs::remove_file(&flag).await;
    tracing::warn!(node = %local.node_id, "leader intérimaire — en attendant le leader d’origine");
}

pub async fn apply_reclaim_flag(state: &AppState) {
    let flag = devforge_cluster::reclaim_flag_path();
    if !flag.is_file() {
        return;
    }
    let ident = tokio::fs::read_to_string(&flag)
        .await
        .ok()
        .and_then(|s| serde_json::from_str::<LocalClusterState>(&s).ok());
    let Some(mut ident) = ident else {
        tracing::error!("cluster-reclaim.json illisible — identity non restaurée");
        return;
    };
    ident.role = NodeRole::Leader;
    ident.acting_leader = false;
    ident.writes_fenced = false;
    if !ident.advertise_url.trim().is_empty() {
        ident.leader_url = ident.advertise_url.clone();
    }
    if let Err(e) = state.cluster.set_local(&ident).await {
        tracing::error!(error = %e, "échec restauration identité leader d’origine");
        return;
    }
    if let Ok(json) = serde_json::to_string_pretty(&ident) {
        let _ = tokio::fs::write(devforge_cluster::failover_identity_path(), json).await;
    }
    let _ = tokio::fs::remove_file(&flag).await;
    tracing::info!(node = %ident.node_id, "leader d’origine repris après intérim");
}

fn spawn_worker_loop(state: AppState) {
    tokio::spawn(async move {
        let mut fail = 0u32;
        let mut last_snap = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(90))
            .unwrap_or_else(std::time::Instant::now);
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            let local = match state.cluster.local().await {
                Ok(l) => l,
                Err(_) => continue,
            };
            if local.role != NodeRole::Worker || local.node_secret.is_empty() {
                continue;
            }
            let client = LeaderClient::new(&local.leader_url);
            match client
                .heartbeat(
                    &local.node_secret,
                    &devforge_cluster::HeartbeatPayload {
                        node_id: local.node_id.clone(),
                        metrics: Some(collect_node_metrics()),
                        ..Default::default()
                    },
                )
                .await
            {
                Ok(ack) => {
                    note_leader_link(true, None);
                    fail = 0;
                    let need_snap = ack.generation > local.snapshot_generation
                        || last_snap.elapsed() > std::time::Duration::from_secs(60);
                    persist_ack(&state, &local, &ack).await;
                    let repl_host = pick_repl_host(&local.leader_url, &ack.repl_host);
                    if !repl_host.is_empty() && ack.repl_port > 0 && !ack.repl_password.is_empty() {
                        spawn_standby_sync(repl_host, ack.repl_port, ack.repl_password.clone());
                    }
                    if need_snap && !crate::control_pg::standby_streaming().await {
                        let secret = if ack.failover_secret.is_empty() {
                            local.node_secret.clone()
                        } else {
                            ack.failover_secret.clone()
                        };
                        if let Ok(bytes) = client.fetch_snapshot(&secret).await {
                            if bytes.len() >= 100 && crate::control_pg::snapshot_is_postgres(&bytes)
                            {
                                let dest = devforge_cluster::snapshot_path();
                                if let Some(parent) = dest.parent() {
                                    let _ = tokio::fs::create_dir_all(parent).await;
                                }
                                let _ = tokio::fs::write(&dest, bytes).await;
                                last_snap = std::time::Instant::now();
                            }
                        }
                    }
                }
                Err(e) => {
                    note_leader_link(false, Some(e.to_string()));
                    fail += 1;
                    let preferred = if local.preferred_leader_url.trim().is_empty() {
                        local.leader_url.clone()
                    } else {
                        local.preferred_leader_url.clone()
                    };
                    let pref = LeaderClient::new(&preferred);
                    if preferred != local.leader_url && pref.ping_health().await {
                        tracing::info!(url = %preferred, "leader d’origine de retour");
                        let mut n = local.clone();
                        n.leader_url = preferred;
                        n.acting_leader = false;
                        let _ = state.cluster.set_local(&n).await;
                        fail = 0;
                        continue;
                    }
                    if fail >= devforge_cluster::FAILOVER_FAIL_STREAK {
                        try_elect(&state, &local).await;
                        fail = 0;
                    }
                }
            }
        }
    });
}

async fn persist_ack(
    state: &AppState,
    local: &LocalClusterState,
    ack: &devforge_cluster::HeartbeatAck,
) {
    let mut n = local.clone();
    if !ack.preferred_leader_id.is_empty() {
        n.preferred_leader_id = ack.preferred_leader_id.clone();
    }
    if !ack.preferred_leader_url.is_empty() {
        n.preferred_leader_url = ack.preferred_leader_url.clone();
    }
    if !ack.failover_secret.is_empty() {
        n.failover_secret = ack.failover_secret.clone();
    }
    if ack.leader_term > n.leader_term {
        n.leader_term = ack.leader_term;
    }
    n.snapshot_generation = ack.generation;
    let _ = state.cluster.set_local(&n).await;
    if !ack.roster.is_empty() {
        if let Ok(json) = serde_json::to_string_pretty(&ack.roster) {
            let _ = tokio::fs::write(devforge_cluster::roster_path(), json).await;
        }
    }
    if let Ok(json) = serde_json::to_string_pretty(&n) {
        let _ = tokio::fs::write(devforge_cluster::failover_identity_path(), json).await;
    }
}

async fn try_elect(state: &AppState, local: &LocalClusterState) {
    let roster: Vec<devforge_cluster::RosterEntry> =
        tokio::fs::read_to_string(devforge_cluster::roster_path())
            .await
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
    if roster.is_empty() {
        return;
    }
    if !local.failover_secret.is_empty() {
        for peer in devforge_cluster::earlier_candidates(&local.node_id, &roster) {
            let c = LeaderClient::new(&peer.advertise_url);
            if let Ok(st) = c.failover_status(&local.failover_secret).await {
                if st.acting_leader {
                    tracing::info!(peer = %peer.id, "suivi du leader intérimaire");
                    let mut n = local.clone();
                    n.leader_url = peer.advertise_url.clone();
                    let _ = state.cluster.set_local(&n).await;
                    return;
                }
            }
        }
    }
    if !devforge_cluster::i_am_failover_winner(&local.node_id, &roster) {
        return;
    }
    let standby = crate::control_pg::standby_streaming().await;
    let snap = devforge_cluster::snapshot_path();
    let mode = if standby {
        "standby"
    } else if snap.is_file() {
        "snapshot"
    } else {
        tracing::warn!(
            "élection gagnée mais ni réplique ni snapshot Postgres — impossible de promouvoir"
        );
        return;
    };
    if let Ok(json) = serde_json::to_string_pretty(local) {
        if let Err(e) = tokio::fs::write(devforge_cluster::failover_identity_path(), json).await {
            tracing::error!(error = %e, "écriture identité failover");
            return;
        }
    } else {
        return;
    }
    if mode == "snapshot" {
        let pending = format!("{}.pending-restore", state.db_path.display());
        if let Err(e) = tokio::fs::copy(&snap, &pending).await {
            tracing::error!(error = %e, "copie snapshot failover");
            return;
        }
    }
    if let Err(e) = tokio::fs::write(devforge_cluster::promote_flag_path(), mode).await {
        tracing::error!(error = %e, "écriture flag promotion");
        return;
    }
    tracing::warn!(node = %local.node_id, "promotion leader intérimaire, redémarrage");
    devforge_cluster::restart_current_process();
}

pub async fn maybe_reclaim_preferred(state: &AppState) {
    let local = match state.cluster.local().await {
        Ok(l) => l,
        Err(_) => return,
    };
    if local.role != NodeRole::Leader || local.acting_leader {
        return;
    }
    if local.node_id != local.preferred_leader_id
        && local.node_id != devforge_cluster::LEADER_NODE_ID
    {
        return;
    }
    let nodes = match state.cluster.list_nodes().await {
        Ok(n) => n,
        Err(_) => {
            reopen_writes(state, &local).await;
            return;
        }
    };
    if devforge_cluster::reopen_hold_path().is_file() {
        let mut still = false;
        for n in &nodes {
            if n.advertise_url.trim().is_empty() || n.id == local.node_id {
                continue;
            }
            let c = LeaderClient::new(&n.advertise_url);
            let Ok(st) = c.failover_status(&local.failover_secret).await else {
                continue;
            };
            if devforge_cluster::must_yield_to_interim(
                &local.node_id,
                local.leader_term,
                &st.node_id,
                st.acting_leader,
                st.leader_term,
            ) {
                still = true;
                break;
            }
        }
        if still {
            reopen_writes(state, &local).await;
            return;
        }
        let _ = tokio::fs::remove_file(devforge_cluster::reopen_hold_path()).await;
    }
    for n in nodes {
        if n.advertise_url.trim().is_empty() || n.id == local.node_id {
            continue;
        }
        let c = LeaderClient::new(&n.advertise_url);
        let Ok(st) = c.failover_status(&local.failover_secret).await else {
            continue;
        };
        if !devforge_cluster::must_yield_to_interim(
            &local.node_id,
            local.leader_term,
            &st.node_id,
            st.acting_leader,
            st.leader_term,
        ) {
            continue;
        }
        let secret = if local.failover_secret.is_empty() {
            local.node_secret.clone()
        } else {
            local.failover_secret.clone()
        };
        let cloned = match c.failover_quiesce(&secret).await {
            Ok(q) if !q.repl_host.is_empty() && q.repl_port > 0 => {
                match crate::control_pg::stage_clone_from(
                    &q.repl_host,
                    q.repl_port,
                    &q.repl_password,
                )
                .await
                {
                    Ok(()) => crate::control_pg::arm_staged_clone().is_ok(),
                    Err(e) => {
                        tracing::error!(error = %e, interim = %n.id, "copie physique de l’intérim impossible");
                        let _ = c.failover_resume(&secret).await;
                        false
                    }
                }
            }
            Ok(_) => {
                let _ = c.failover_resume(&secret).await;
                false
            }
            Err(e) => {
                tracing::warn!(error = %e, "quiesce intérim indisponible, repli sur le dump");
                false
            }
        };
        if !cloned {
            let Ok(bytes) = c.fetch_snapshot(&secret).await else {
                tracing::error!(interim = %n.id, "snapshot intérim injoignable — écritures conservées");
                continue;
            };
            if !crate::control_pg::snapshot_is_postgres(&bytes) {
                tracing::error!(interim = %n.id, "snapshot intérim invalide — écritures conservées");
                continue;
            }
            let pending = format!("{}.pending-restore", state.db_path.display());
            if let Err(e) = tokio::fs::write(&pending, &bytes).await {
                tracing::error!(error = %e, "écriture pending-restore");
                continue;
            }
        }
        // La copie est sur disque : on ferme les écritures seulement pour le redémarrage.
        let mut resumed = local.clone();
        if st.leader_term > resumed.leader_term {
            resumed.leader_term = st.leader_term;
        }
        resumed.writes_fenced = true;
        resumed.acting_leader = false;
        resumed.role = NodeRole::Leader;
        if let Err(e) = state.cluster.set_local(&resumed).await {
            tracing::error!(error = %e, "fence des écritures");
            let _ = c.failover_resume(&secret).await;
            continue;
        }
        resumed.writes_fenced = false;
        if let Ok(json) = serde_json::to_string_pretty(&resumed) {
            let _ = tokio::fs::write(devforge_cluster::reclaim_flag_path(), json).await;
        }
        let pref_url = if local.advertise_url.is_empty() {
            local.leader_url.clone()
        } else {
            local.advertise_url.clone()
        };
        let _ = c.failover_demote(&secret, &pref_url).await;
        tracing::info!(interim = %n.id, "restauration snapshot intérim, redémarrage");
        devforge_cluster::restart_current_process();
    }
    reopen_writes(state, &local).await;
}

/// Un échec de copie ne doit pas laisser le leader d’origine en lecture seule.
async fn reopen_writes(state: &AppState, local: &LocalClusterState) {
    if !local.writes_fenced {
        return;
    }
    let mut open = local.clone();
    open.writes_fenced = false;
    if let Err(e) = state.cluster.set_local(&open).await {
        tracing::error!(error = %e, "réouverture des écritures");
        return;
    }
    tracing::warn!("intérim injoignable — écritures rouvertes sur le leader d’origine");
}

/// Quiesce dont le délai de 120 s a disparu avec le processus.
pub async fn release_orphan_fence(state: &AppState) {
    let Ok(local) = state.cluster.local().await else {
        return;
    };
    if !local.writes_fenced || !local.acting_leader {
        return;
    }
    let _ = crate::control_pg::resume_after_clone().await;
    let mut open = local;
    open.writes_fenced = false;
    if let Err(e) = state.cluster.set_local(&open).await {
        tracing::error!(error = %e, "réouverture intérim");
        return;
    }
    tracing::warn!("quiesce orphelin — écritures rouvertes sur l’intérim");
}

/// Tant que `writes_fenced` est vrai, seules les lectures passent.
pub async fn fence_stale_leader(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if matches!(
        *req.method(),
        Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
    ) || req.uri().path() == "/api/v1/cluster/reopen-writes"
    {
        return next.run(req).await;
    }
    let fenced = state
        .cluster
        .local()
        .await
        .map(|l| l.writes_fenced)
        .unwrap_or(false);
    if !fenced {
        return next.run(req).await;
    }
    (
        StatusCode::CONFLICT,
        Json(json!({
            "error": "Control plane cédé à un leader intérimaire. Ce nœud n’accepte plus d’écritures.",
            "hint": "La reprise restaure le snapshot de l’intérim puis redémarre ce processus."
        })),
    )
        .into_response()
}

pub fn spawn_fence_watch(state: AppState) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            maybe_reclaim_preferred(&state).await;
        }
    });
}

#[cfg(test)]
mod repl_host_tests {
    use super::pick_repl_host;

    #[test]
    fn lan_leader_url_wins_over_public_advert() {
        assert_eq!(
            pick_repl_host("http://10.1.0.58:8000", "web.jeser.app"),
            "10.1.0.58"
        );
        assert_eq!(
            pick_repl_host("http://nas.local:8000/", "web.jeser.app"),
            "nas.local"
        );
    }

    #[test]
    fn public_leader_url_keeps_advert() {
        assert_eq!(
            pick_repl_host("https://web.jeser.app", "web.jeser.app"),
            "web.jeser.app"
        );
        assert_eq!(
            pick_repl_host("https://forge.example.com", "10.0.0.2"),
            "10.0.0.2"
        );
    }

    #[test]
    fn loopback_leader_url_is_ignored() {
        assert_eq!(
            pick_repl_host("http://127.0.0.1:8000", "10.0.0.2"),
            "10.0.0.2"
        );
        assert_eq!(pick_repl_host("http://127.0.0.1:8000", ""), "");
    }
}

#[cfg(test)]
mod local_status_tests {
    use super::{local_public_json, parse_workload_line, LeaderLinkView};
    use devforge_cluster::{LocalClusterState, NodeMetrics, NodeRole};

    #[test]
    fn parse_workload_keeps_devforge_containers() {
        let app = parse_workload_line("df-abc123\tUp 2 hours\trunning").unwrap();
        assert_eq!(app.kind, "app");
        assert_eq!(app.state, "running");
        let preview = parse_workload_line("df-dev-abc\tUp 1 minute\trunning").unwrap();
        assert_eq!(preview.kind, "preview");
        let proxy = parse_workload_line("devforge-traefik\tUp 3 days\trunning").unwrap();
        assert_eq!(proxy.kind, "proxy");
        assert!(parse_workload_line("nginx\tUp\trunning").is_none());
        assert!(parse_workload_line("\t\t").is_none());
    }

    #[test]
    fn joined_worker_json_hides_secret_and_lists_work() {
        let mut local = LocalClusterState::default();
        local.role = NodeRole::Worker;
        local.node_secret = "sekret-xyz".into();
        local.node_id = "node-1".into();
        local.node_name = "atelier".into();
        local.leader_url = "https://leader.example".into();
        local.advertise_url = "http://10.0.0.8:8000".into();
        let workloads = vec![parse_workload_line("df-abc\tUp\trunning").unwrap()];
        let value = local_public_json(
            &local,
            "2.0.163",
            &NodeMetrics::default(),
            &LeaderLinkView {
                state: "ok",
                checked_at: Some("2026-09-28T00:00:00Z".into()),
                detail: None,
            },
            &workloads,
        );
        let raw = value.to_string();
        assert!(!raw.contains("sekret-xyz"));
        assert_eq!(value["joined"], true);
        assert_eq!(value["role"], "worker");
        assert_eq!(value["link"]["state"], "ok");
        assert_eq!(value["workloads"][0]["kind"], "app");
        assert_eq!(value["version"], "2.0.163");
    }

    #[test]
    fn standalone_json_is_not_a_joined_worker() {
        let local = LocalClusterState::default();
        let workloads = vec![parse_workload_line("df-abc\tUp\trunning").unwrap()];
        let value = local_public_json(
            &local,
            "2.0.163",
            &NodeMetrics::default(),
            &LeaderLinkView {
                state: "ok",
                checked_at: Some("2026-09-28T00:00:00Z".into()),
                detail: Some("ne doit pas fuiter".into()),
            },
            &workloads,
        );
        assert_eq!(value["joined"], false);
        assert_eq!(value["role"], "leader");
        assert_eq!(value["link"]["state"], "unknown");
        assert!(value["link"]["detail"].is_null());
        assert_eq!(value["workloads"].as_array().map(|a| a.len()), Some(0));
    }
}
