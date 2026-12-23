use async_trait::async_trait;
use chrono::{DateTime, Utc};
use devforge_agent::{build_core_registry, AgentRunner, ProjectStore, ToolRegistry};
use devforge_backup::{BackupFacade, InstanceBackupService, MemoryBackupStore};
use devforge_cluster::{ClusterAwareExecutor, ClusterFacade, ClusterStore};
use devforge_database::DatabaseFacade;
use devforge_deploy::{executor_from_env, DeployFacade};
use devforge_domain::DomainFacade;
use devforge_env::{EnvFacade, EnvStore, EnvVar, MemoryEnvStore};
use devforge_github::{
    client_from_env, client_from_token, GitHubClient, GitHubFacade, HttpGitHubClient,
};
use devforge_mcp::McpFacade;
use devforge_ports::PortsFacade;
use devforge_proxy::ProxyFacade;
use devforge_runner::RunnerFacade;
use devforge_shared::{ProjectTestContext, Result as DfResult};
use devforge_storage::StorageFacade;
use devforge_update::UpdateFacade;
use devforge_wireguard::WireguardFacade;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{postgres::PgPoolOptions, FromRow, PgPool};
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    /// Filesystem path of the SQLite DB (for instance backup/restore).
    pub db_path: std::path::PathBuf,
    pub registry: Arc<ToolRegistry>,
    pub agent: Arc<AgentRunner>,
    pub databases: Arc<DatabaseFacade>,
    pub mcp: Arc<McpFacade>,
    pub env: Arc<EnvFacade>,
    pub deploy: Arc<DeployFacade>,
    pub github: Arc<GitHubFacade>,
    pub ports: Arc<PortsFacade>,
    pub domains: Arc<DomainFacade>,
    pub proxy: Arc<ProxyFacade>,
    pub wireguard: Arc<WireguardFacade>,
    pub storage: Arc<StorageFacade>,
    pub backup: Arc<BackupFacade>,
    pub updater: Arc<UpdateFacade>,
    pub runners: Arc<RunnerFacade>,
    pub cluster: Arc<ClusterFacade>,
    pub cron_scheduler: Arc<devforge_cron::CronScheduler>,
    /// Un slot de build par nœud.
    pub deploy_queue: Arc<crate::deploy_queue::DeployQueue>,
    /// Active backends: executor / github / storage / llm.
    pub backends: Arc<BackendModes>,
    /// Tokens d'installation GitHub App en cache (P2-02).
    pub gh_tokens: Arc<devforge_github::app_auth::InstallationTokenCache>,
}

#[derive(Debug)]
pub struct BackendModes {
    pub executor: &'static str,
    pub github: std::sync::RwLock<String>,
    pub storage: std::sync::RwLock<String>,
    pub database: &'static str,
    pub llm: std::sync::RwLock<String>,
}

impl BackendModes {
    pub fn github_mode(&self) -> String {
        self.github
            .read()
            .map(|m| m.clone())
            .unwrap_or_else(|_| "stub".into())
    }

    pub fn set_github_mode(&self, mode: impl Into<String>) {
        if let Ok(mut g) = self.github.write() {
            *g = mode.into();
        }
    }

    pub fn storage_mode(&self) -> String {
        self.storage
            .read()
            .map(|m| m.clone())
            .unwrap_or_else(|_| "memory".into())
    }

    pub fn set_storage_mode(&self, mode: impl Into<String>) {
        if let Ok(mut g) = self.storage.write() {
            *g = mode.into();
        }
    }

    pub fn llm_mode(&self) -> String {
        self.llm
            .read()
            .map(|m| m.clone())
            .unwrap_or_else(|_| "stub".into())
    }

    pub fn set_llm_mode(&self, mode: impl Into<String>) {
        if let Ok(mut g) = self.llm.write() {
            *g = mode.into();
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Project {
    pub id: i64,
    pub uuid: String,
    pub name: String,
    pub slug: String,
    pub status: String,
    pub git_repository: Option<String>,
    pub git_branch: Option<String>,
    pub server_id: Option<String>,
    pub workdir: Option<String>,
    pub test_command: Option<String>,
    pub production_url: Option<String>,
    pub workspace_uuid: String,
    pub build_pack: String,
    pub port: i64,
    pub is_static: i64,
    /// NULL = hérite / non défini ; 0 = off ; 1 = on (barrière Traefik SSO).
    pub is_sso_protected: Option<i64>,
    /// NULL = non défini ; 1 = app gère son propre login (pas de ForwardAuth).
    pub has_own_user_system: Option<i64>,
    pub publish_directory: Option<String>,
    pub base_directory: String,
    pub docker_compose_location: Option<String>,
    /// Chemin du Dockerfile relatif à la racine du dépôt. Vide/NULL = `Dockerfile` dans le contexte de build.
    pub dockerfile_path: Option<String>,
    /// Contexte `docker build`, relatif à la racine du dépôt. Vide/NULL = `base_directory`.
    pub docker_build_context: Option<String>,
    /// 1 (default) = auto-deploy on push ; 0 = manual only.
    pub auto_deploy: i64,
    /// 1 = `docker run --gpus all` au prochain déploiement.
    pub gpu_nvidia: i64,
    /// 1 = `docker run --device /dev/dri` au prochain déploiement.
    pub gpu_dri: i64,
    /// Montages `source:cible[:ro]` appliqués au `docker run` (JSON).
    pub volumes_json: String,
    /// Ports extra, sidecars, limites, healthcheck (JSON).
    pub runtime_json: String,
    /// Zone publique de l'app. Vide = zone du groupe, sinon le domaine principal.
    #[serde(default)]
    pub domain_apex: String,
    /// Branche de l'environnement dev (`dev-…` / `dev.…`). NULL = désactivé.
    #[serde(default)]
    #[sqlx(default)]
    pub dev_branch: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Deployment {
    pub id: i64,
    pub uuid: String,
    pub project_id: i64,
    pub status: String,
    pub git_sha: Option<String>,
    pub git_message: Option<String>,
    pub logs: Option<String>,
    pub error_summary: Option<String>,
    pub error_hint: Option<String>,
    pub live_revision_sha: Option<String>,
    /// `production` ou `dev`. Vide (anciennes requêtes) = production.
    #[serde(default)]
    #[sqlx(default)]
    pub environment: String,
    pub finished_at: Option<String>,
    /// Horodatage si l’échec a été ignoré (badge Échec acquitté).
    #[serde(default)]
    #[sqlx(default)]
    pub dismissed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

pub(crate) struct SqliteProjectStore {
    pub(crate) pool: PgPool,
    pub(crate) deploy: Arc<DeployFacade>,
    pub(crate) deploy_queue: Arc<crate::deploy_queue::DeployQueue>,
    /// Rempli après construction de `AppState` pour réveiller le Coordinateur.
    app: std::sync::OnceLock<AppState>,
}

impl SqliteProjectStore {
    pub(crate) fn bind_app(&self, state: AppState) {
        let _ = self.app.set(state);
    }
}

#[async_trait]
impl ProjectStore for SqliteProjectStore {
    async fn list_projects(&self) -> DfResult<Vec<Value>> {
        let rows = sqlx::query_as::<_, Project>("SELECT * FROM projects ORDER BY name ASC")
            .fetch_all(&self.pool)
            .await
            .map_err(|e| devforge_shared::DevForgeError::Message(e.to_string()))?;
        Ok(rows
            .into_iter()
            .map(|p| {
                json!({
                    "uuid": p.uuid,
                    "name": p.name,
                    "status": p.status,
                    "git_repository": p.git_repository,
                    "git_branch": p.git_branch,
                    "production_url": p.production_url,
                    "auto_deploy": p.auto_deploy != 0,
                })
            })
            .collect())
    }

    async fn get_project(&self, uuid: &str) -> DfResult<Option<Value>> {
        let row = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE uuid = $1")
            .bind(uuid)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| devforge_shared::DevForgeError::Message(e.to_string()))?;
        let Some(p) = row else {
            return Ok(None);
        };
        let deps: Vec<(String, String, Option<String>, Option<String>, String)> = sqlx::query_as(
            r#"SELECT d.uuid, d.status, d.git_sha, d.git_message, d.created_at
               FROM deployments d
               WHERE d.project_id = $1
               ORDER BY d.id DESC LIMIT 5"#,
        )
        .bind(p.id)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();
        let deployments: Vec<Value> = deps
            .into_iter()
            .map(|(uuid, status, sha, msg, created)| {
                json!({
                    "uuid": uuid,
                    "status": status,
                    "git_sha": sha,
                    "git_message": msg,
                    "created_at": created,
                })
            })
            .collect();
        Ok(Some(json!({
            "uuid": p.uuid,
            "name": p.name,
            "slug": p.slug,
            "status": p.status,
            "git_repository": p.git_repository,
            "git_branch": p.git_branch,
            "production_url": p.production_url,
            "build_pack": p.build_pack,
            "port": p.port,
            "workdir": p.workdir,
            "test_command": p.test_command,
            "auto_deploy": p.auto_deploy != 0,
            "recent_deployments": deployments,
        })))
    }

    async fn resolve_project(&self, uuid: &str) -> DfResult<Option<ProjectTestContext>> {
        let row = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE uuid = $1")
            .bind(uuid)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| devforge_shared::DevForgeError::Message(e.to_string()))?;
        Ok(row.map(|p| ProjectTestContext {
            project_uuid: p.uuid,
            server_id: p.server_id.unwrap_or_default(),
            workdir: p.workdir.unwrap_or_default(),
            test_command: p.test_command.unwrap_or_default(),
            timeout: None,
        }))
    }

    async fn deployment_logs(&self, uuid: &str) -> DfResult<Value> {
        let row = sqlx::query_as::<_, Deployment>("SELECT * FROM deployments WHERE uuid = $1")
            .bind(uuid)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| devforge_shared::DevForgeError::Message(e.to_string()))?;
        match row {
            Some(d) => Ok(json!({
                "ok": true,
                "deployment_uuid": d.uuid,
                "status": d.status,
                "logs": d.logs.unwrap_or_default()
            })),
            None => Ok(json!({"ok": false, "error": format!("Déploiement introuvable: {uuid}")})),
        }
    }

    async fn list_deployments(&self, project_uuid: &str) -> DfResult<Value> {
        let project = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE uuid = $1")
            .bind(project_uuid)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| devforge_shared::DevForgeError::Message(e.to_string()))?;
        let Some(p) = project else {
            return Ok(
                json!({"ok": false, "error": format!("projet introuvable: {project_uuid}")}),
            );
        };
        let deps: Vec<(
            String,
            String,
            Option<String>,
            Option<String>,
            String,
            String,
        )> = sqlx::query_as(
            r#"SELECT uuid, status, git_sha, git_message, created_at, environment
               FROM deployments
               WHERE project_id = $1
               ORDER BY id DESC LIMIT 15"#,
        )
        .bind(p.id)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();
        let deployments: Vec<Value> = deps
            .into_iter()
            .map(|(uuid, status, sha, msg, created, env)| {
                json!({
                    "uuid": uuid,
                    "status": status,
                    "git_sha": sha,
                    "git_message": msg,
                    "created_at": created,
                    "environment": env,
                })
            })
            .collect();
        Ok(
            json!({"ok": true, "project_uuid": project_uuid, "deployments": deployments, "count": deployments.len()}),
        )
    }

    async fn cancel_deployment(&self, deployment_uuid: &str) -> DfResult<Value> {
        let now = now_str();
        let updated = sqlx::query(
            "UPDATE deployments SET status = 'cancelled', finished_at = $1, updated_at = $1 WHERE uuid = $2 AND status IN ('queued', 'running', 'deploying')"
        )
        .bind(&now)
        .bind(deployment_uuid)
        .execute(&self.pool)
        .await
        .map_err(|e| devforge_shared::DevForgeError::Message(e.to_string()))?;
        if updated.rows_affected() == 0 {
            return Ok(json!({"ok": false, "error": "déploiement introuvable ou déjà terminé"}));
        }
        let _ = sqlx::query(
            "UPDATE projects SET status = 'idle', updated_at = $1 WHERE id = (SELECT project_id FROM deployments WHERE uuid = $2)"
        )
        .bind(&now)
        .bind(deployment_uuid)
        .execute(&self.pool)
        .await;
        Ok(json!({"ok": true, "deployment_uuid": deployment_uuid, "status": "cancelled"}))
    }

    async fn trigger_deploy(
        &self,
        project_uuid: &str,
        _git_sha: Option<String>,
        message: &str,
    ) -> DfResult<Value> {
        // Récupérer le projet
        let project = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE uuid = $1")
            .bind(project_uuid)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| devforge_shared::DevForgeError::Message(e.to_string()))?;

        let Some(project) = project else {
            return Ok(json!({
                "ok": false,
                "error": format!("Projet introuvable : {project_uuid}")
            }));
        };

        // L'agent ne publie pas tout seul : accord humain (grant court) requis, sauf si un
        // admin a activé la publication autonome de CE projet (journalisée plus bas).
        let autonomous = match devforge_agent::guard::deploy_gate(&self.pool, project_uuid).await {
            devforge_agent::guard::DeployGate::Grant => None,
            devforge_agent::guard::DeployGate::Autonomous(a) => Some(a),
            devforge_agent::guard::DeployGate::Locked => {
                return Ok(json!({
                    "ok": false,
                    "error": "Accord explicite requis avant publication.",
                    "hint": "POST /api/v1/projects/{uuid}/publish-approval puis relance trigger_deploy.",
                    "code": "publish_approval_required"
                }));
            }
        };

        // Vérifier les pré-requis
        let git_repo = project.git_repository.as_deref().unwrap_or("").trim();
        if git_repo.is_empty() {
            return Ok(json!({
                "ok": false,
                "error": "git_repository manquant — configure le projet ou crée un dépôt avec create_github_repo",
                "hint": "Le déploiement nécessite un dépôt Git configuré."
            }));
        }

        let workdir = project.workdir.as_deref().unwrap_or("").trim();
        if workdir.is_empty() {
            return Ok(json!({
                "ok": false,
                "error": "workdir manquant — le projet doit avoir un répertoire de travail défini",
                "hint": "Configure le workdir du projet avant de déployer."
            }));
        }

        let Some(app) = self.app.get().cloned() else {
            return Ok(json!({
                "ok": false,
                "error": "DevForge pas encore prêt (AppState non lié) — réessaie dans quelques secondes"
            }));
        };

        // Créer le déploiement
        let dep_uuid = new_uuid();
        let now = now_str();

        sqlx::query(
            r#"INSERT INTO deployments (
                uuid, project_id, status, git_sha, git_message, logs, finished_at, created_at, updated_at
            ) VALUES ($1, $2, 'queued', $3, $4, $5, NULL, $6, $7)"#,
        )
        .bind(&dep_uuid)
        .bind(project.id)
        .bind("pending")
        .bind(message)
        .bind(match &autonomous {
            Some(a) => format!(
                "[devforge] publication autonome (sans accord de 15 min) — réglage activé par {} le {}\n[devforge] démarrage du déploiement…\n",
                a.enabled_by_label.as_deref().unwrap_or("un admin"),
                a.enabled_at
            ),
            None => "[devforge] démarrage du déploiement…\n".to_string(),
        })
        .bind(&now)
        .bind(&now)
        .execute(&self.pool)
        .await
        .map_err(|e| devforge_shared::DevForgeError::Message(e.to_string()))?;

        if let Some(a) = &autonomous {
            crate::receipts::record_autonomous_publish(&self.pool, &project, a, &dep_uuid).await;
        }

        sqlx::query("UPDATE projects SET status = 'deploying', updated_at = $1 WHERE id = $2")
            .bind(&now)
            .bind(project.id)
            .execute(&self.pool)
            .await
            .map_err(|e| devforge_shared::DevForgeError::Message(e.to_string()))?;

        // Même chemin que le déploiement manuel (labels Traefik, finalisation, réparation),
        // dans une tâche détachée : l'appel (agent / MCP) ne bloque plus pendant tout le
        // build. Avant, un timeout MCP droppait le future → déploiement bloqué en « running ».
        let (tx, rx) = tokio::sync::oneshot::channel::<Option<Deployment>>();
        {
            let app = app.clone();
            let dep_uuid = dep_uuid.clone();
            tokio::spawn(async move {
                let project_uuid = project.uuid.clone();
                crate::routes::finish_manual_deploy(&app, project, dep_uuid.clone(), None).await;
                let dep =
                    sqlx::query_as::<_, Deployment>("SELECT * FROM deployments WHERE uuid = $1")
                        .bind(&dep_uuid)
                        .fetch_optional(&app.pool)
                        .await
                        .ok()
                        .flatten();
                if dep.as_ref().is_some_and(|d| d.status == "success") {
                    let _ =
                        crate::routes::wake_deploy_success(&app, &project_uuid, &dep_uuid).await;
                }
                let _ = tx.send(dep);
            });
        }

        // Builds courts : on renvoie le résultat final ; sinon statut « running » tout de suite.
        match tokio::time::timeout(std::time::Duration::from_secs(20), rx).await {
            Ok(Ok(Some(dep))) => {
                let ok = dep.status == "success";
                let sha = dep.git_sha.clone().unwrap_or_else(|| "unknown".into());
                Ok(json!({
                    "ok": ok,
                    "deployment_uuid": dep.uuid,
                    "status": dep.status,
                    "git_sha": sha,
                    "logs": dep.logs.unwrap_or_default(),
                    "message": if ok {
                        format!("✓ Déploiement {} réussi ({})", dep_uuid, sha)
                    } else {
                        format!("✗ Déploiement {} : {}", dep_uuid, dep.status)
                    }
                }))
            }
            _ => Ok(json!({
                "ok": true,
                "async": true,
                "deployment_uuid": dep_uuid,
                "status": "running",
                "message": format!(
                    "Déploiement {dep_uuid} lancé en arrière-plan — suis-le avec get_deployment_logs"
                ),
            })),
        }
    }
}

/// SQLite-backed env store for project variables.
pub struct SqliteEnvStore {
    pool: PgPool,
}

#[async_trait]
impl EnvStore for SqliteEnvStore {
    async fn list(&self, project_uuid: &str) -> DfResult<Vec<EnvVar>> {
        let rows: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT key, value, secret FROM project_env_vars WHERE project_uuid = $1 ORDER BY key",
        )
        .bind(project_uuid)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| devforge_shared::DevForgeError::Message(e.to_string()))?;
        Ok(rows
            .into_iter()
            .map(|(key, value, secret)| EnvVar {
                key,
                value,
                secret: secret != 0,
                preview_allowed: false,
            })
            .collect())
    }

    async fn get(&self, project_uuid: &str, key: &str) -> DfResult<Option<EnvVar>> {
        let row: Option<(String, String, i64)> = sqlx::query_as(
            "SELECT key, value, secret FROM project_env_vars WHERE project_uuid = $1 AND key = $2",
        )
        .bind(project_uuid)
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| devforge_shared::DevForgeError::Message(e.to_string()))?;
        Ok(row.map(|(key, value, secret)| EnvVar {
            key,
            value,
            secret: secret != 0,
            preview_allowed: false,
        }))
    }

    async fn upsert(&self, project_uuid: &str, var: EnvVar) -> DfResult<EnvVar> {
        let key = var.key.trim().to_string();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(devforge_shared::DevForgeError::Message(
                "clé env invalide (A-Z, 0-9, _)".into(),
            ));
        }
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            r#"INSERT INTO project_env_vars (project_uuid, key, value, secret, preview_allowed, updated_at)
               VALUES ($1, $2, $3, $4, $5, $6)
               ON CONFLICT(project_uuid, key) DO UPDATE SET
                 value = excluded.value,
                 secret = excluded.secret,
                 preview_allowed = excluded.preview_allowed,
                 updated_at = excluded.updated_at"#,
        )
        .bind(project_uuid)
        .bind(&key)
        .bind(&var.value)
        .bind(if var.secret { 1 } else { 0 })
        .bind(if var.preview_allowed { 1 } else { 0 })
        .bind(&now)
        .execute(&self.pool)
        .await
        .map_err(|e| devforge_shared::DevForgeError::Message(e.to_string()))?;
        Ok(EnvVar {
            key,
            value: var.value,
            secret: var.secret,
            preview_allowed: var.preview_allowed,
        })
    }

    async fn delete(&self, project_uuid: &str, key: &str) -> DfResult<bool> {
        let res = sqlx::query("DELETE FROM project_env_vars WHERE project_uuid = $1 AND key = $2")
            .bind(project_uuid)
            .bind(key)
            .execute(&self.pool)
            .await
            .map_err(|e| devforge_shared::DevForgeError::Message(e.to_string()))?;
        Ok(res.rows_affected() > 0)
    }
}

impl AppState {
    pub async fn new(database_url: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let db_path = devforge_backup::sqlite_path_from_url(database_url);
        if let Err(e) = crate::control_pg::adopt_staged_clone_if_armed().await {
            tracing::error!(error = %e, "copie de reprise du control plane inutilisable");
        }
        let promote =
            std::fs::read_to_string(devforge_cluster::promote_flag_path()).unwrap_or_default();
        if promote.trim() == "standby" {
            crate::control_pg::takeover_from_standby().await?;
        }
        let pending = PathBuf::from(format!("{}.pending-restore", db_path.display()));
        let pending_pg = std::fs::read(&pending)
            .ok()
            .is_some_and(|b| crate::control_pg::snapshot_is_postgres(&b));
        let restored_sqlite = if pending_pg {
            false
        } else {
            InstanceBackupService::apply_pending_restore(&db_path).unwrap_or(false)
        };

        let pg_url = crate::control_pg::ensure(database_url).await?;
        let restored_pg = if pending_pg {
            let bytes = std::fs::read(&pending)?;
            crate::control_pg::restore_snapshot(&bytes).await?;
            let _ = std::fs::remove_file(&pending);
            true
        } else {
            false
        };
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .connect(&pg_url)
            .await?;

        if restored_sqlite {
            crate::control_pg::replace_from_sqlite(&pool, &db_path).await?;
        } else if !restored_pg {
            crate::control_pg::import_legacy_sqlite(&pool, &db_path).await?;
        }

        crate::secret_box::init();
        crate::db::migrate(&pool).await?;

        let cluster_store: Arc<dyn ClusterStore> =
            Arc::new(crate::cluster_store::SqliteClusterStore { pool: pool.clone() });
        let cluster = Arc::new(ClusterFacade::new(cluster_store.clone()));
        {
            let instance_url: String = sqlx::query_as::<_, (String,)>(
                "SELECT instance_url FROM instance_settings WHERE id = 1",
            )
            .fetch_optional(&pool)
            .await?
            .map(|r| r.0)
            .unwrap_or_default();
            let instance_name: String = sqlx::query_as::<_, (String,)>(
                "SELECT instance_name FROM instance_settings WHERE id = 1",
            )
            .fetch_optional(&pool)
            .await?
            .map(|r| r.0)
            .unwrap_or_default();
            if let Err(e) = cluster.ensure_leader(&instance_name, &instance_url).await {
                tracing::warn!(error = %e, "cluster seed leader");
            }
        }

        let (inner_executor, executor_mode) = executor_from_env();
        let executor: Arc<dyn devforge_deploy::RemoteExecutor> =
            Arc::new(ClusterAwareExecutor::new(inner_executor, cluster_store));
        let (gh_client, github_mode, github_token) = resolve_github_client(&pool).await;
        let storage = Arc::new(StorageFacade::memory());
        let s3_cfg = crate::backup_routes::load_s3_config(&pool).await;
        storage.apply_config_unchecked(s3_cfg).await;
        let storage_mode = storage.mode().await;
        let backup = Arc::new(BackupFacade::new(
            Arc::new(MemoryBackupStore::new()),
            storage.clone(),
        ));
        let (_, llm_mode) = devforge_llm::provider_from_env();
        let llm_mode = llm_mode.to_string();

        let backends = Arc::new(BackendModes {
            executor: executor_mode,
            github: std::sync::RwLock::new(github_mode.to_string()),
            storage: std::sync::RwLock::new(storage_mode.clone()),
            database: "postgres",
            llm: std::sync::RwLock::new(llm_mode.clone()),
        });
        tracing::info!(
            executor = executor_mode,
            github = %github_mode,
            storage = %storage_mode,
            llm = %llm_mode,
            "backends runtime"
        );

        let deploy = Arc::new(DeployFacade::new(executor.clone()));
        let github = Arc::new(GitHubFacade::new(gh_client, github_mode));
        if let Some(t) = github_token {
            github.set_token(Some(t));
        }
        let mcp = Arc::new(McpFacade::with_http_client());
        let _mem = MemoryEnvStore::new();
        let env = Arc::new(EnvFacade::new(Arc::new(SqliteEnvStore {
            pool: pool.clone(),
        })));
        let ports = Arc::new(PortsFacade::new(Arc::new(
            crate::infra_sqlite::SqlitePortStore { pool: pool.clone() },
        )));
        let apply_server =
            std::env::var("DEVFORGE_DEFAULT_SERVER_ID").unwrap_or_else(|_| "default".into());

        let mut domains = DomainFacade::new(Arc::new(crate::infra_sqlite::SqliteDomainStore {
            pool: pool.clone(),
        }));
        let mut proxy = ProxyFacade::new(Arc::new(crate::infra_sqlite::SqliteProxyStore {
            pool: pool.clone(),
        }));
        let mut wireguard =
            WireguardFacade::new(Arc::new(crate::infra_sqlite::SqliteWireguardStore {
                pool: pool.clone(),
            }));
        if executor_mode != "stub" {
            domains = domains.with_executor(executor.clone(), apply_server.clone());
            proxy = proxy.with_executor(executor.clone(), apply_server.clone());
            wireguard = wireguard.with_executor(executor.clone(), apply_server);
        }
        let domains = Arc::new(domains);
        let proxy = Arc::new(proxy);
        let wireguard = Arc::new(wireguard);
        let deploy_queue = Arc::new(crate::deploy_queue::DeployQueue::new());
        let project_store = Arc::new(SqliteProjectStore {
            pool: pool.clone(),
            deploy: deploy.clone(),
            deploy_queue: deploy_queue.clone(),
            app: std::sync::OnceLock::new(),
        });
        let store: Arc<dyn ProjectStore> = project_store.clone();
        let registry = Arc::new(build_core_registry(
            deploy.clone(),
            github.clone(),
            store,
            mcp.clone(),
            env.clone(),
            Arc::new(pool.clone()),
        ));
        let agent = Arc::new(AgentRunner::new(registry.clone()));
        let updater = Arc::new(UpdateFacade::from_env(github.clone(), deploy.executor()));

        let runners = Arc::new(RunnerFacade::new(
            Arc::new(crate::runner_store::SqliteRunnerStore { pool: pool.clone() }),
            deploy.executor(),
            github.clone(),
        ));

        let cron_scheduler = Arc::new(devforge_cron::CronScheduler::new(
            pool.clone(),
            executor.clone(),
        ));

        let state = Self {
            pool,
            db_path,
            registry,
            agent,
            databases: Arc::new(DatabaseFacade::new()),
            mcp,
            env,
            deploy,
            github,
            ports,
            domains,
            proxy,
            wireguard,
            storage,
            backup,
            updater,
            runners,
            cluster,
            cron_scheduler,
            deploy_queue,
            backends,
            gh_tokens: Arc::new(devforge_github::app_auth::InstallationTokenCache::default()),
        };

        project_store.bind_app(state.clone());

        if let Err(e) = crate::mcp_routes::load_mcp_from_db(&state).await {
            tracing::warn!(error = %e, "chargement MCP depuis SQLite");
        }
        crate::mcp_routes::bind_mcp_store(&state).await;

        Ok(state)
    }

    /// État minimal pour les tests MCP / assistant (exécuteur stub, pas de Docker).
    #[cfg(test)]
    pub async fn for_tests(pool: PgPool) -> Self {
        crate::db::migrate(&pool).await.expect("migrate");
        crate::secret_box::init();
        let executor: Arc<dyn devforge_deploy::RemoteExecutor> =
            Arc::new(devforge_deploy::StubRemoteExecutor::new());
        let deploy = Arc::new(DeployFacade::new(executor.clone()));
        let github = Arc::new(GitHubFacade::new(
            Arc::new(devforge_github::StubGitHubClient),
            "off",
        ));
        let mcp = Arc::new(McpFacade::stub());
        let env = Arc::new(EnvFacade::new(Arc::new(SqliteEnvStore {
            pool: pool.clone(),
        })));
        let ports = Arc::new(PortsFacade::new(Arc::new(
            crate::infra_sqlite::SqlitePortStore { pool: pool.clone() },
        )));
        let domains = Arc::new(DomainFacade::new(Arc::new(
            crate::infra_sqlite::SqliteDomainStore { pool: pool.clone() },
        )));
        let proxy = Arc::new(ProxyFacade::new(Arc::new(
            crate::infra_sqlite::SqliteProxyStore { pool: pool.clone() },
        )));
        let wireguard = Arc::new(WireguardFacade::new(Arc::new(
            crate::infra_sqlite::SqliteWireguardStore { pool: pool.clone() },
        )));
        let storage = Arc::new(StorageFacade::memory());
        let backup = Arc::new(BackupFacade::new(
            Arc::new(MemoryBackupStore::new()),
            storage.clone(),
        ));
        let deploy_queue = Arc::new(crate::deploy_queue::DeployQueue::new());
        let project_store = Arc::new(SqliteProjectStore {
            pool: pool.clone(),
            deploy: deploy.clone(),
            deploy_queue: deploy_queue.clone(),
            app: std::sync::OnceLock::new(),
        });
        let store: Arc<dyn ProjectStore> = project_store.clone();
        let registry = Arc::new(build_core_registry(
            deploy.clone(),
            github.clone(),
            store,
            mcp.clone(),
            env.clone(),
            Arc::new(pool.clone()),
        ));
        let agent = Arc::new(AgentRunner::new(registry.clone()));
        let updater = Arc::new(UpdateFacade::from_env(github.clone(), deploy.executor()));
        let runners = Arc::new(RunnerFacade::new(
            Arc::new(crate::runner_store::SqliteRunnerStore { pool: pool.clone() }),
            executor.clone(),
            github.clone(),
        ));
        let cluster_store: Arc<dyn ClusterStore> =
            Arc::new(crate::cluster_store::SqliteClusterStore { pool: pool.clone() });
        let cluster = Arc::new(ClusterFacade::new(cluster_store));
        let cron_scheduler = Arc::new(devforge_cron::CronScheduler::new(
            pool.clone(),
            executor,
        ));
        let state = Self {
            pool,
            db_path: PathBuf::from("/tmp/devforge-test.db"),
            registry,
            agent,
            databases: Arc::new(DatabaseFacade::new()),
            mcp,
            env,
            deploy,
            github,
            ports,
            domains,
            proxy,
            wireguard,
            storage,
            backup,
            updater,
            runners,
            cluster,
            cron_scheduler,
            deploy_queue,
            backends: Arc::new(BackendModes {
                executor: "stub",
                github: std::sync::RwLock::new("off".into()),
                storage: std::sync::RwLock::new("memory".into()),
                database: "postgres",
                llm: std::sync::RwLock::new("stub".into()),
            }),
            gh_tokens: Arc::new(devforge_github::app_auth::InstallationTokenCache::default()),
        };
        project_store.bind_app(state.clone());
        crate::mcp_routes::advertise_local_tools(&state).await;
        crate::mcp_routes::bind_mcp_store(&state).await;
        state
    }

    /// Client GitHub isolé, sans toucher au token d’instance.
    pub fn github_from_token(token: &str) -> Arc<GitHubFacade> {
        let (client, mode) = client_from_token(token);
        let gh = Arc::new(GitHubFacade::new(client, mode));
        let t = token.trim();
        if !t.is_empty() {
            gh.set_token(Some(t.to_string()));
        }
        gh
    }

    /// Persist + hot-reload GitHub HTTP client (PAT). Empty token → off.
    pub async fn configure_github(
        &self,
        token: &str,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let t = token.trim().to_string();
        let now = now_str();
        sqlx::query("UPDATE instance_settings SET github_token = $1, updated_at = $2 WHERE id = 1")
            .bind(crate::secret_box::seal_compat(&t))
            .bind(&now)
            .execute(&self.pool)
            .await?;

        if t.is_empty() {
            let (client, mode) = client_from_token("");
            self.github.set_client(client, mode);
            self.github.set_token(None);
            self.backends.set_github_mode(mode);
            return Ok(());
        }

        let probe = HttpGitHubClient::new(&t);
        let user = probe.current_user().await?;
        if user.login.is_empty() {
            return Err("token GitHub invalide (login vide)".into());
        }
        let (client, mode) = client_from_token(&t);
        self.github.set_client(client, mode);
        self.github.set_token(Some(t.clone()));
        self.backends.set_github_mode(mode);
        if std::env::var("DEVFORGE_GITHUB_TOKEN").is_err() {
            std::env::set_var("DEVFORGE_GITHUB_TOKEN", &t);
        }
        Ok(())
    }

    /// Persist + hot-reload LLM provider. Empty key → stub (unless ollama).
    pub async fn configure_llm(
        &self,
        provider: &str,
        api_key: &str,
        model: &str,
        base_url: &str,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let provider = provider.trim().to_lowercase();
        let provider = if provider.is_empty() {
            "auto".to_string()
        } else {
            provider
        };
        let api_key = api_key.trim().to_string();
        let model = {
            let m = model.trim();
            if m.is_empty() {
                "gpt-4o-mini".to_string()
            } else {
                m.to_string()
            }
        };
        let base_url = base_url.trim().to_string();
        let now = now_str();
        sqlx::query(
            "UPDATE instance_settings SET llm_provider = $1, llm_api_key = $2, llm_model = $3, llm_base_url = $4, updated_at = $5 WHERE id = 1",
        )
        .bind(&provider)
        .bind(&api_key)
        .bind(&model)
        .bind(&base_url)
        .bind(&now)
        .execute(&self.pool)
        .await?;

        if provider == "stub" {
            let (llm, mode) = devforge_llm::provider_from_config("stub", "", "gpt-4o-mini", None);
            self.agent.set_llm(llm, mode.clone()).await;
            self.backends.set_llm_mode(mode);
            return Ok(());
        }

        // Recharge toute la chaîne (priorité) plutôt qu’un seul provider.
        self.reload_llm_chain().await
    }

    /// La chaîne LLM est résolue par compte au moment du chat. Plus de client global partagé.
    pub async fn reload_llm_chain(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Ok(())
    }

    pub async fn llm_for_user(
        &self,
        user_uuid: &str,
    ) -> (Arc<dyn devforge_llm::LlmProvider>, String) {
        resolve_llm_provider(&self.pool, user_uuid, None).await
    }

    /// Libellé du modèle pour un écran qui s'ouvre (accueil de l'assistant).
    /// Lit le dernier état en base, sans sonde réseau : `resolve_llm_provider` re-ping
    /// les fournisseurs dont la sonde a plus de 10 minutes, et la sonde Ollama attend
    /// jusqu'à 90 s. Le client Android coupe la lecture à 45 s et affiche « timeout »,
    /// alors que `/health` répond tout de suite. L'appel réel (message, accord, routine)
    /// passe toujours par `llm_for_user`, qui sonde au moment d'utiliser le modèle.
    pub async fn llm_mode_cached(&self, user_uuid: &str) -> String {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            r#"SELECT name, healthy
               FROM llm_providers
               WHERE enabled = 1 AND user_uuid = $1
               ORDER BY priority ASC, name ASC"#,
        )
        .bind(user_uuid)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();
        let names: Vec<String> = rows
            .into_iter()
            .filter(|(_, healthy)| *healthy != 0)
            .map(|(name, _)| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .collect();
        llm_label_from_rows(&names)
    }

    /// Worker de spec. Ne passe pas par la chaîne des agents : celle-ci ne garde que les
    /// providers dont la sonde est OK, met « Ollama NAS » en tête (préférence Agents),
    /// et s'arrête sur la première réponse non vide. Ollama NAS a donc répondu seul
    /// avec un JSON d'exemple, sans appeler les outils.
    /// Ici on appelle les autres modèles configurés (Gemini, xAI, Demeter), même si
    /// leur sonde n'est plus fraîche. Demeter reste inclus : il parle Ollama mais
    /// appelle les outils. Seul un fournisseur dont le nom contient « Ollama » est écarté.
    pub async fn llm_for_spec_worker(
        &self,
        user_uuid: &str,
    ) -> Option<(Arc<dyn devforge_llm::LlmProvider>, String)> {
        let preferred = crate::user_prefs::agents_llm_provider(&self.pool, user_uuid).await;
        resolve_spec_worker_provider(&self.pool, user_uuid, &preferred).await
    }

    /// Chaîne LLM des agents autonomes (Coordinateur, auto-réparation, agents cron/événement) :
    /// le provider choisi dans « Agents autonomes » passe en tête, les autres restent en repli.
    pub async fn llm_for_agents(
        &self,
        user_uuid: &str,
    ) -> (Arc<dyn devforge_llm::LlmProvider>, String) {
        let preferred = crate::user_prefs::agents_llm_provider(&self.pool, user_uuid).await;
        resolve_llm_provider(
            &self.pool,
            user_uuid,
            (!preferred.is_empty()).then_some(preferred.as_str()),
        )
        .await
    }
}

fn normalize_chat_base(provider: &str, base_url: &str) -> String {
    let clean = base_url.trim().trim_end_matches('/').to_string();
    if provider == "ollama" {
        if clean.is_empty() {
            return "http://127.0.0.1:11434/v1".into();
        }
        if clean.ends_with("/v1") {
            return clean;
        }
        return format!("{clean}/v1");
    }
    if clean.is_empty() {
        return devforge_llm::OpenAiCompatibleProvider::default_base_url(provider)
            .unwrap_or("")
            .to_string();
    }
    clean
}

/// Une sonde récente reste valable : le chat ne re-ping pas Gemini puis Demeter puis Ollama
/// avant d'ouvrir la réponse (Cloudflare coupe à 100 s sans octet).
const LLM_PROBE_FRESH_SECS: i64 = 600;

/// Même forme que le mode renvoyé par `resolve_llm_provider` : un nom, `chain:a>b`, ou `stub`.
/// Plus le score est haut, plus le modèle passe devant dans la chaîne automatique.
/// La priorité configurée ne départage que deux scores égaux.
fn model_intelligence(name: &str, provider: &str, model: &str) -> i32 {
    let blob = format!("{name} {provider} {model}").to_ascii_lowercase();
    let mut score = 40i32;
    const STRONG: &[&str] = &[
        "grok-4", "grok-3", "gpt-5", "gpt-4", "o1", "o3", "claude-opus", "claude-sonnet",
        "claude-4", "gemini-2", "gemini-1.5-pro", "gemini-pro", "deepseek", "mistral-large",
        "qwen-max", "70b", ":70b",
    ];
    const WEAK: &[&str] = &[
        "mini", "nano", "tiny", "haiku", "flash", ":1b", ":3b", ":7b", ":8b", "phi-",
    ];
    if STRONG.iter().any(|s| blob.contains(s)) {
        score += 50;
    }
    if WEAK.iter().any(|s| blob.contains(s)) {
        score -= 30;
    }
    if blob.contains("ollama") && score < 80 {
        score -= 25;
    }
    if provider == "stub" {
        score = 0;
    }
    score
}

fn llm_label_from_rows(names: &[String]) -> String {
    match names.len() {
        0 => "stub".into(),
        1 => names[0].clone(),
        _ => format!("chain:{}", names.join(">")),
    }
}

fn llm_probe_is_fresh(last_probe_at: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
    let Ok(ts) = chrono::DateTime::parse_from_rfc3339(last_probe_at.trim()) else {
        return false;
    };
    let age = now.signed_duration_since(ts.with_timezone(&chrono::Utc));
    age.num_seconds() >= 0 && age.num_seconds() < LLM_PROBE_FRESH_SECS
}

struct LlmProviderRow {
    id: String,
    name: String,
    provider: String,
    key: String,
    base: String,
    model: String,
    healthy: i64,
    last_probe_at: String,
    resolved_model: String,
}

fn chain_entry_for(row: &LlmProviderRow, model: &str) -> Option<devforge_llm::ChainEntry> {
    let chat_base = normalize_chat_base(&row.provider, &row.base);
    let (provider, mode) = devforge_llm::provider_from_config(
        &row.provider,
        &row.key,
        model,
        if chat_base.is_empty() {
            None
        } else {
            Some(chat_base.as_str())
        },
    );
    if mode == "stub" {
        return None;
    }
    Some(devforge_llm::ChainEntry {
        label: row.name.clone(),
        provider,
    })
}

/// Place le provider préféré en tête sans changer l'ordre des autres.
fn prefer_first<T>(rows: &mut Vec<T>, is_preferred: impl Fn(&T) -> bool) {
    if let Some(pos) = rows.iter().position(is_preferred) {
        let row = rows.remove(pos);
        rows.insert(0, row);
    }
}

/// Chaîne de la spec : modèles configurés qui savent appeler des outils.
/// Ollama est listé dans les logs puis écarté, sans servir de repli.
async fn resolve_spec_worker_provider(
    pool: &PgPool,
    user_uuid: &str,
    preferred_id: &str,
) -> Option<(Arc<dyn devforge_llm::LlmProvider>, String)> {
    let rows: Vec<(
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        i64,
    )> = sqlx::query_as(
        r#"SELECT id, name, provider, api_key, base_url, model,
                  COALESCE(resolved_model, ''), COALESCE(catalog_id, ''), enabled
           FROM llm_providers
           WHERE user_uuid = $1
           ORDER BY priority ASC, name ASC"#,
    )
    .bind(user_uuid)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let brief: Vec<(&str, &str, &str, &str, bool)> = rows
        .iter()
        .map(|r| {
            (
                r.0.as_str(),
                r.1.as_str(),
                r.2.as_str(),
                r.7.as_str(),
                r.8 != 0,
            )
        })
        .collect();
    let (order, skipped) = devforge_agent::sdd::choose_spec_providers(&brief, preferred_id);
    if !skipped.is_empty() {
        let why: Vec<String> = skipped
            .iter()
            .map(|(name, reason)| format!("{name}: {reason}"))
            .collect();
        tracing::info!(skipped = %why.join(" | "), "spec : fournisseurs écartés");
    }
    let mut entries = Vec::new();
    let mut labels = Vec::new();
    for decision in order {
        let Some(row) = rows.iter().find(|r| r.0 == decision.id) else {
            continue;
        };
        let model = if row.6.trim().is_empty() {
            row.5.trim()
        } else {
            row.6.trim()
        };
        let model = if model.is_empty() { "auto" } else { model };
        let built = LlmProviderRow {
            id: row.0.clone(),
            name: row.1.clone(),
            provider: row.2.clone(),
            key: row.3.clone(),
            base: row.4.clone(),
            model: model.to_string(),
            healthy: 1,
            last_probe_at: String::new(),
            resolved_model: model.to_string(),
        };
        let Some(entry) = chain_entry_for(&built, model) else {
            tracing::info!(provider = %row.1, "spec : configuration incomplète, écarté");
            continue;
        };
        labels.push(entry.label.clone());
        entries.push(entry);
    }
    if entries.is_empty() {
        tracing::warn!(user = %user_uuid, "spec : aucun modèle à outils utilisable");
        return None;
    }
    tracing::info!(used = %labels.join(" > "), "spec : modèles appelés");
    if entries.len() == 1 {
        // Chaîne d'un seul modèle : on garde ResilientLlmProvider pour les nouveaux essais (429/5xx).
        let label = labels.remove(0);
        let single = Arc::new(devforge_llm::ResilientLlmProvider::new(entries));
        return Some((single, label));
    }
    let mode = devforge_agent::sdd::provider_label_for_user(&format!("chain:{}", labels.join(">")));
    let resilient = Arc::new(devforge_llm::ResilientLlmProvider::new(entries));
    Some((resilient, mode))
}

async fn resolve_llm_provider(
    pool: &PgPool,
    user_uuid: &str,
    preferred_id: Option<&str>,
) -> (Arc<dyn devforge_llm::LlmProvider>, String) {
    let rows: Vec<(
        String,
        String,
        String,
        String,
        String,
        String,
        i64,
        String,
        String,
        String,
    )> = sqlx::query_as(
        r#"SELECT id, name, provider, api_key, base_url, model,
                  COALESCE(healthy, 0), COALESCE(last_probe_at, ''), COALESCE(resolved_model, ''),
                  COALESCE(catalog_id, '')
           FROM llm_providers
           WHERE enabled = 1 AND user_uuid = $1
           ORDER BY priority ASC, name ASC"#,
    )
    .bind(user_uuid)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let preferred_was_absent = preferred_id.is_none();
    let now = chrono::Utc::now();
    let now_str = now.to_rfc3339();
    let mut rows = rows;
    if rows.is_empty() {
        return devforge_llm::provider_from_config("stub", "", "gpt-4o-mini", None);
    }
    if let Some(pref) = preferred_id {
        prefer_first(&mut rows, |r| r.0 == pref);
    }
    let rows: Vec<LlmProviderRow> = rows
        .into_iter()
        .map(
            |(
                id,
                name,
                provider,
                key,
                base,
                model,
                healthy,
                last_probe_at,
                resolved_model,
                _catalog,
            )| {
                LlmProviderRow {
                    id,
                    name,
                    provider,
                    key,
                    base,
                    model,
                    healthy,
                    last_probe_at,
                    resolved_model,
                }
            },
        )
        .collect();

    let mut slots: Vec<Option<devforge_llm::ChainEntry>> = Vec::with_capacity(rows.len());
    let mut scores: Vec<i32> = Vec::with_capacity(rows.len());
    let mut pending: Vec<(usize, LlmProviderRow)> = Vec::new();
    for (i, row) in rows.into_iter().enumerate() {
        let cached = row.healthy != 0 && llm_probe_is_fresh(&row.last_probe_at, now);
        let model = if row.resolved_model.trim().is_empty() {
            row.model.trim()
        } else {
            row.resolved_model.trim()
        };
        if cached && !model.is_empty() && model != "auto" {
            if let Some(entry) = chain_entry_for(&row, model) {
                tracing::info!(provider = %row.name, model, "LLM sonde récente — réutilisée");
                scores.push(model_intelligence(&row.name, &row.provider, model));
                slots.push(Some(entry));
                continue;
            }
        }
        scores.push(model_intelligence(&row.name, &row.provider, model));
        slots.push(None);
        pending.push((i, row));
    }

    if !pending.is_empty() {
        let pool = pool.clone();
        let probed = futures_util::future::join_all(pending.into_iter().map(|(i, row)| {
            let pool = pool.clone();
            let now_str = now_str.clone();
            async move {
                let probe = devforge_llm::probe(&devforge_llm::ProbeRequest {
                    provider: row.provider.clone(),
                    base_url: row.base.clone(),
                    api_key: row.key.clone(),
                    model: row.model.clone(),
                })
                .await;
                let _ = sqlx::query(
                    r#"UPDATE llm_providers
                       SET healthy = $1, last_probe_at = $2, last_probe_error = $3, resolved_model = $4
                       WHERE id = $5"#,
                )
                .bind(if probe.ok { 1i64 } else { 0i64 })
                .bind(&now_str)
                .bind(probe.error.as_deref().unwrap_or(""))
                .bind(&probe.resolved_model)
                .bind(&row.id)
                .execute(&pool)
                .await;
                (i, row, probe)
            }
        }))
        .await;

        for (i, row, probe) in probed {
            if !probe.ok {
                tracing::warn!(
                    provider = %row.name,
                    error = %probe.error.as_deref().unwrap_or("?"),
                    "LLM health KO — exclu de la chaîne"
                );
                continue;
            }
            let Some(entry) = chain_entry_for(&row, &probe.resolved_model) else {
                continue;
            };
            if let Some(slot) = scores.get_mut(i) {
                *slot = model_intelligence(&row.name, &row.provider, &probe.resolved_model);
            }
            tracing::info!(
                provider = %row.name,
                model = %probe.resolved_model,
                latency_ms = probe.latency_ms,
                "LLM health OK — dans la chaîne"
            );
            slots[i] = Some(entry);
        }
    }

    let mut ranked: Vec<(usize, i32, devforge_llm::ChainEntry)> = slots
        .into_iter()
        .enumerate()
        .filter_map(|(i, slot)| slot.map(|entry| (i, scores.get(i).copied().unwrap_or(0), entry)))
        .collect();
    // Sans préférence explicite (assistant, chat) : le modèle le plus capable passe devant.
    // Deux scores égaux gardent l'ordre de priorité configuré.
    if preferred_was_absent && ranked.len() > 1 {
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    }
    let mut chain = Vec::new();
    let mut labels = Vec::new();
    for (_, _, entry) in ranked {
        labels.push(entry.label.clone());
        chain.push(entry);
    }
    if chain.len() == 1 {
        // Un seul modèle : nouveaux essais sur 429/5xx/timeout quand même (P1-09).
        let label = labels[0].clone();
        return (
            Arc::new(devforge_llm::ResilientLlmProvider::new(chain)),
            label,
        );
    }
    if chain.len() > 1 {
        let mode = format!("chain:{}", labels.join(">"));
        let resilient = Arc::new(devforge_llm::ResilientLlmProvider::new(chain));
        return (resilient, mode);
    }
    tracing::warn!(user = %user_uuid, "aucun LLM healthy pour ce compte — stub");
    devforge_llm::provider_from_config("stub", "", "gpt-4o-mini", None)
}

async fn resolve_github_client(
    pool: &PgPool,
) -> (
    Arc<dyn devforge_github::GitHubClient>,
    &'static str,
    Option<String>,
) {
    if let Ok(token) =
        std::env::var("DEVFORGE_GITHUB_TOKEN").or_else(|_| std::env::var("GITHUB_TOKEN"))
    {
        if !token.trim().is_empty() {
            let (c, m) = client_from_token(&token);
            return (c, m, Some(token));
        }
    }
    let row: Option<(String,)> =
        sqlx::query_as("SELECT github_token FROM instance_settings WHERE id = 1")
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
    if let Some((stored,)) = row {
        let token = crate::secret_box::open_compat(&stored);
        if !token.trim().is_empty() {
            let (c, m) = client_from_token(&token);
            return (c, m, Some(token));
        }
    }
    let (c, m) = client_from_env();
    (c, m, None)
}

pub fn now_str() -> String {
    let n: DateTime<Utc> = Utc::now();
    n.to_rfc3339()
}

pub fn new_uuid() -> String {
    Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferred_agent_provider_goes_first() {
        let mut rows = vec!["ollama", "gemini", "xai"];
        prefer_first(&mut rows, |r| *r == "xai");
        assert_eq!(rows, vec!["xai", "ollama", "gemini"]);
        prefer_first(&mut rows, |r| *r == "absent");
        assert_eq!(rows, vec!["xai", "ollama", "gemini"]);
    }

    #[test]
    fn cached_label_uses_known_names_without_a_probe() {
        assert_eq!(llm_label_from_rows(&[]), "stub");
        assert_eq!(llm_label_from_rows(&["Ollama NAS".into()]), "Ollama NAS");
        assert_eq!(
            llm_label_from_rows(&["Ollama NAS".into(), "Gemini".into()]),
            "chain:Ollama NAS>Gemini"
        );
    }

    #[test]
    fn stronger_models_outrank_a_small_local_one() {
        let strong = model_intelligence("xAI", "xai", "grok-4");
        let mini = model_intelligence("Petit", "openai", "gpt-4o-mini");
        let local = model_intelligence("Ollama NAS", "ollama", "llama3.2:3b");
        assert!(strong > mini);
        assert!(mini > local);
        assert!(model_intelligence("Gemini", "gemini", "gemini-2.5-pro") > local);
    }

    fn fresh_probe_skips_repin_within_ten_minutes() {
        let now = Utc::now();
        let recent = (now - chrono::Duration::seconds(30)).to_rfc3339();
        assert!(llm_probe_is_fresh(&recent, now));
        let stale = (now - chrono::Duration::seconds(LLM_PROBE_FRESH_SECS + 5)).to_rfc3339();
        assert!(!llm_probe_is_fresh(&stale, now));
        assert!(!llm_probe_is_fresh("", now));
    }
}
