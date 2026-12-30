#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod acme_routes;
mod actions_routes;
mod agent_runs;
mod android_routes;
mod assistant;
mod assistant_apps;
mod assistant_live;
mod assistant_mcp;
mod assistant_mcp_install;
#[cfg(test)]
mod assistant_mcp_tests;
mod assistant_skills;
mod assistant_web;
mod auth_routes;
mod auto_deploy;
mod auto_deploy_guard;
mod backup_routes;
mod cluster_routes;
mod cluster_store;
mod control_pg;
mod correction;
mod cron_routes;
mod cursor_worker;
mod cursor_worker_routes;
mod db;
mod deploy_queue;
mod detect_svc;
mod dev_env;
mod dns;
mod dns_failover;
mod docker_gc;
mod docker_gc_routes;
mod domain_catalog;
mod draft;
mod draft_origin;
mod draft_routes;
mod git_routes;
mod github_app_events;
mod github_app_routes;
mod github_auth;
mod github_checks;
mod github_migration;
mod github_repos;
mod grok_bot;
#[cfg(test)]
mod grok_bot_tests;
mod group_routes;
mod host_access;
mod infra_routes;
mod infra_sqlite;
mod kube_routes;
mod llm_routes;
mod mcp_brand;
mod mcp_oauth;
mod mcp_routes;
mod memory_routes;
mod mobile_routes;
mod page_watch;
mod page_watch_routes;
#[cfg(test)]
mod page_watch_tests;
mod paths;
mod peer_forward;
mod platform_sso;
#[cfg(test)]
mod platform_sso_tests;
mod playbooks;
#[cfg(test)]
mod playbooks_tests;
mod pocket_id;
mod pr_previews;
mod project_oidc;
mod project_oidc_routes;
mod project_pg;
mod project_pg_routes;
mod receipts;
mod restart_policy;
mod rich_chat;
mod routes;
mod run_events;
mod run_routes;
mod runner_routes;
mod runner_store;
mod secret_box;
mod security;
mod skill_routes;
mod spec_routes;
mod sso;
mod sso_routes;
mod state;
mod static_web;
mod token_routes;
mod tray;
mod update_routes;
mod user_prefs;
mod wake_causes;
mod wake_gate;
mod worker;

use axum::{middleware, routing::get, Json, Router};
use serde_json::{json, Value};
use state::AppState;
use std::net::SocketAddr;
use std::sync::Arc;
use tower_http::trace::TraceLayer;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

async fn api_root() -> Json<Value> {
    Json(json!({"name":"DevForge Server","docs":"/api/v1/health"}))
}

fn listen_port() -> u16 {
    std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8000)
}

fn listen_addr() -> (SocketAddr, u16) {
    let host = std::env::var("HOST").unwrap_or_else(|_| "0.0.0.0".into());
    let port = listen_port();
    let addr = format!("{host}:{port}")
        .parse()
        .unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], port)));
    (addr, port)
}

async fn endpoint_is_up(port: u16) -> bool {
    let url = format!("http://127.0.0.1:{port}/api/v1/health");
    let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(400))
        .build()
    else {
        return false;
    };
    client
        .get(url)
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}

async fn serve_http(app: Router, label: &str) -> Result<(), Box<dyn std::error::Error>> {
    let (addr, port) = listen_addr();
    tracing::info!("DevForge {label} listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let public = format!("http://127.0.0.1:{port}");
    let shutdown = tray::start(&public);
    paths::maybe_open_browser(&public);
    axum::serve(listener, app)
        .with_graceful_shutdown(tray::until_exit(shutdown))
        .await?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();
    paths::apply_launch_flags();
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                "devforge_server=debug,devforge_llm=info,tower_http=info".into()
            }),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();
    paths::apply_install_layout();

    // Conteneur proxy du navigateur : pas de base, pas de volume, uniquement le filtre SSRF.
    if std::env::var("DEVFORGE_BROWSER_PROXY").ok().as_deref() == Some("1") {
        if let Err(e) = devforge_agent::browser::serve_proxy().await {
            eprintln!("proxy navigateur : {e}");
            std::process::exit(1);
        }
        return Ok(());
    }

    if paths::is_packaged_app() {
        let port = listen_port();
        if endpoint_is_up(port).await {
            tracing::info!("DevForge tourne déjà");
            paths::maybe_open_browser(&format!("http://127.0.0.1:{port}"));
            return Ok(());
        }
    }

    // Après le contrôle d'instance unique : ne pas retirer le rendu d'un processus déjà en vie.
    devforge_agent::browser::cleanup_leftover_containers().await;
    // Un proxy déjà là peut dater d'avant la mise à jour : le remplacer sans bloquer le démarrage.
    tokio::spawn(async {
        devforge_agent::browser::replace_obsolete_proxy_on_startup().await;
    });

    let database_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite:devforge.db?mode=rwc".into());
    let state = AppState::new(&database_url).await?;
    worker::apply_promote_flag(&state).await;
    worker::apply_reclaim_flag(&state).await;
    worker::release_orphan_fence(&state).await;

    if let Err(e) = worker::consume_pending_join(&state).await {
        tracing::error!(error = %e, "échec join cluster (fichier pending)");
    }
    worker::maybe_start_heartbeat(&state).await;

    let local_role = state.cluster.local().await.ok();
    if local_role
        .as_ref()
        .map(worker::is_worker_role)
        .unwrap_or(false)
    {
        tracing::info!("mode worker — pas d’UI produit");
        {
            // Rétrogradé pendant une bascule DNS : remettre les cibles d'origine.
            let st = state.clone();
            tokio::spawn(async move { crate::dns_failover::restore(&st).await });
        }
        // Email ACME valable (réglage / admin) avant toute (re)création du proxy.
        let acme = acme_routes::refresh(&state.pool).await;
        tracing::info!(
            acme_email_set = acme.is_some(),
            "email ACME du proxy résolu (worker)"
        );
        if let Err(e) = state.proxy.ensure_traefik().await {
            tracing::error!(error = %e, "Traefik worker — les domaines de ce nœud peuvent être injoignables");
        } else {
            tracing::info!("Traefik worker ready");
        }
        {
            let proxy = state.proxy.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(120));
                interval.tick().await;
                loop {
                    interval.tick().await;
                    if let Err(e) = proxy.ensure_traefik().await {
                        tracing::error!(error = %e, "Traefik worker watchdog");
                    }
                }
            });
        }
        let mut app = worker::worker_router(state.clone())
            .layer(middleware::from_fn(security::static_cache_headers))
            .layer(security::cors_layer())
            .layer(TraceLayer::new_for_http());
        app = worker::with_static_fallback(app);
        serve_http(app, "worker").await?;
        return Ok(());
    }

    // Kubernetes : le routage passe par l'ingress controller du cluster, pas par Traefik/Docker.
    let kube_runtime = devforge_shared::runtime_backend::RuntimeBackend::from_env().is_kubernetes();

    worker::maybe_reclaim_preferred(&state).await;
    worker::spawn_fence_watch(state.clone());
    // Snapshot de bascule entre nœuds DevForge (pg_dump via Docker) : sans objet sous
    // Kubernetes (Postgres du chart ou externe, sauvegardé à part) — il échouait toutes les 30 s.
    if !kube_runtime {
        cluster_routes::spawn_snapshot_loop(state.clone());
    }
    cluster_routes::spawn_evacuate_watch(state.clone());
    project_pg::spawn_standby_loop(state.clone());

    // Ensure Traefik reverse proxy is running (durable fix for outage 2026-09-11).
    // If the container was deleted/stopped, recreate/start it before accepting requests.
    // Email ACME valable (réglage / admin) avant toute (re)création du proxy.
    let acme = acme_routes::refresh(&state.pool).await;
    tracing::info!(
        acme_email_set = acme.is_some(),
        "email ACME du proxy résolu"
    );
    if kube_runtime {
        tracing::info!(
            "DEVFORGE_RUNTIME=kubernetes — proxy Traefik Docker, GC Docker et auto-update désactivés"
        );
    } else if let Err(e) = state.proxy.ensure_traefik().await {
        tracing::error!(error = %e, "Failed to ensure Traefik container — proxy may be unavailable");
    } else {
        tracing::info!("Traefik reverse proxy ready");
    }

    // Watchdog: periodic health check for Traefik (fix for 2026-09-14 outage).
    // Every 2 minutes (reduced from 5), ensure Traefik exists and is running.
    // More frequent checks catch disappearances faster after deploys or network changes.
    if !kube_runtime {
        let proxy = state.proxy.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(120));
            interval.tick().await; // Skip first tick (already checked above)
            loop {
                interval.tick().await;
                if let Err(e) = proxy.ensure_traefik().await {
                    tracing::error!(error = %e, "Traefik watchdog: failed to ensure proxy");
                } else {
                    tracing::debug!("Traefik watchdog: proxy verified");
                }
            }
        });
    }

    crate::dns::spawn_dns_loop(state.clone());
    crate::dns_failover::spawn_loop(state.clone());
    crate::restart_policy::spawn_loop(state.clone());
    crate::peer_forward::spawn_loop(state.clone());
    if !kube_runtime {
        crate::docker_gc_routes::spawn_loop(state.clone());
    }
    // P2 : actions coupées par le redémarrage → « issue inconnue », avant toute reprise.
    receipts::recover_at_boot(&state.pool).await;
    routes::resume_deploy_queue(state.clone());
    run_routes::install_launcher(&state);
    routes::resume_agent_runs(state.clone());
    memory_routes::spawn_maintenance(state.clone());
    rich_chat::install_routine_runner(state.clone());
    // P3 : surveillance de pages, sur le tic du planificateur cron (baux SQL par surveillance).
    page_watch::install(state.pool.clone());

    // Background sync for GitHub runners (Docker + Actions status → SQLite snapshot).
    {
        let worker = state.runners.sync_worker();
        tokio::spawn(async move {
            worker.run_loop().await;
        });
        // Auto-réparation des runners dont l’inscription GitHub n’est plus valable.
        let st = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(180)).await;
            loop {
                let n = st.runners.self_heal_once().await;
                if n > 0 {
                    tracing::info!(count = n, "runners recréés automatiquement");
                }
                tokio::time::sleep(std::time::Duration::from_secs(120)).await;
            }
        });
        // Inscription GitHub supprimée : désactiver vite pour couper le crash-loop.
        let st = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(25)).await;
            loop {
                let n = st.runners.enforce_health_once().await;
                if n > 0 {
                    tracing::info!(count = n, "runners désactivés (inscription GitHub supprimée)");
                }
                tokio::time::sleep(std::time::Duration::from_secs(20)).await;
            }
        });
    }

    // Background scheduler for automatic instance backups (local + S3).
    {
        let scheduler = Arc::new(devforge_backup::BackupScheduler::new(
            state.pool.clone(),
            state.storage.clone(),
            state.db_path.clone(),
        ));
        tokio::spawn(async move {
            scheduler
                .run_loop(|| crate::control_pg::dump_snapshot())
                .await;
        });
    }

    // Background scheduler for project cron jobs.
    {
        let scheduler = state.cron_scheduler.clone();
        tokio::spawn(async move {
            scheduler.run_loop().await;
        });
    }

    // Routines de l'assistant personnel (cron, discrètes).
    {
        let state_assistant = state.clone();
        tokio::spawn(async move {
            assistant::run_loop(state_assistant).await;
        });
    }

    // Agents autonomes déclenchés par cron (project_agents.trigger_type=cron).
    {
        let state_agents = state.clone();
        tokio::spawn(async move {
            routes::agent_cron_loop(state_agents).await;
        });
    }

    // Déploiements orphelins (aucune tâche vivante) → échec, puis verrous projet
    // `deploying` sans déploiement actif → libérés. Toutes les 5 min (et au boot).
    {
        let state_reap = state.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(300));
            loop {
                interval.tick().await;
                let n = deploy_queue::reap_orphans(
                    &state_reap.deploy_queue,
                    &state_reap.pool,
                    chrono::Duration::minutes(30),
                )
                .await;
                if n > 0 {
                    tracing::info!(count = n, "Déploiements orphelins nettoyés");
                }
                // Premier tick immédiat : couvre aussi le démarrage.
                let freed = deploy_queue::release_orphan_project_locks(
                    &state_reap.pool,
                    chrono::Duration::minutes(2),
                )
                .await;
                if !freed.is_empty() {
                    tracing::info!(count = freed.len(), "Verrous projet orphelins libérés");
                }
            }
        });
    }

    // Auto-deploy poller: filet si webhook GitHub non configuré sur le repo.
    {
        let state_ad = state.clone();
        tokio::spawn(async move {
            auto_deploy::run_loop(state_ad).await;
        });
    }

    // P8 : livraisons app webhook restées en « received » après un redémarrage.
    {
        let state_resume = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            let n = github_app_events::resume_pending_deliveries(&state_resume).await;
            if n > 0 {
                tracing::info!(count = n, "Livraisons webhook GitHub App reprises");
            }
        });
    }

    {
        let state_c = state.clone();
        tokio::spawn(async move {
            correction::run_loop(state_c).await;
        });
    }

    if !kube_runtime {
        // En mode k8s la mise à jour passe par Helm (`helm upgrade`), pas par Docker.
        update_routes::spawn_auto_update(state.clone());
    }
    cursor_worker_routes::spawn_autostart(state.clone());

    // Advertise agent tools on the local MCP server surface.
    mcp_routes::advertise_local_tools(&state).await;

    let mut app = Router::new()
        .merge(auth_routes::router())
        .merge(token_routes::router())
        .merge(platform_sso::router())
        .merge(routes::router())
        .merge(infra_routes::router())
        .merge(memory_routes::router())
        .merge(run_routes::router())
        .merge(receipts::router())
        .merge(playbooks::router())
        .merge(skill_routes::router())
        .merge(grok_bot::router())
        .merge(page_watch_routes::router())
        .merge(rich_chat::router())
        .merge(wake_gate::router())
        .merge(backup_routes::router())
        .merge(sso_routes::router())
        .merge(acme_routes::router())
        .merge(docker_gc_routes::router())
        .merge(project_oidc_routes::router())
        .merge(dev_env::router())
        .merge(project_pg_routes::router())
        .merge(llm_routes::router())
        .merge(mcp_routes::router())
        .merge(mcp_oauth::router())
        .merge(mcp_brand::router())
        .merge(runner_routes::router())
        .merge(actions_routes::router())
        .merge(git_routes::router())
        .merge(github_app_routes::router())
        .merge(github_migration::router())
        .merge(pr_previews::router())
        .merge(github_repos::router())
        .merge(github_app_events::router())
        .merge(draft_routes::router())
        .merge(correction::router())
        .merge(group_routes::router())
        .merge(domain_catalog::router())
        .merge(update_routes::router())
        .merge(cron_routes::router())
        .merge(spec_routes::router())
        .merge(mobile_routes::router())
        .merge(assistant::router())
        .merge(android_routes::router())
        .merge(cluster_routes::router())
        .merge(kube_routes::router())
        .merge(cursor_worker_routes::router())
        .merge(worker::exec_route())
        .route("/", get(auth_routes::marketing_home))
        .route("/index.html", get(auth_routes::marketing_home))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            token_routes::enforce_api_token_write,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            cluster_routes::replicate_writes,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            worker::fence_stale_leader,
        ))
        .layer(middleware::from_fn(security::static_cache_headers))
        .layer(security::cors_layer())
        .layer(TraceLayer::new_for_http())
        .with_state(state.clone());

    // Front Astro : `web/` à côté du programme, share/devforge (Flatpak), ou DEVFORGE_STATIC_DIR.
    if let Some(root) = paths::web_dir() {
        tracing::info!(path = %root.display(), "serving static web assets");
        app = static_web::with_static_dir(app, &root);
    }
    let mcp_shutdown = state.mcp.clone();
    serve_http(app, "server").await?;
    mcp_shutdown.shutdown().await;
    Ok(())
}
