//! Provisionnement de clients OIDC dédiés par projet déployé.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

use crate::pocket_id;
use crate::sso::load_sso_settings;
use crate::state::Project;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ProjectOidcClient {
    pub project_uuid: String,
    pub client_id: String,
    pub client_secret: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProvisionProjectResult {
    pub client_id: String,
    pub created_client: bool,
    pub created_secret: bool,
    pub callbacks: Vec<String>,
}

pub async fn load_project_oidc_client(
    pool: &sqlx::PgPool,
    project_uuid: &str,
) -> Option<ProjectOidcClient> {
    sqlx::query_as::<_, ProjectOidcClient>(
        "SELECT project_uuid, client_id, client_secret, created_at, updated_at 
         FROM project_oidc_clients WHERE project_uuid = $1",
    )
    .bind(project_uuid)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

/// Génère un client_id stable basé sur le slug du projet.
pub fn derive_client_id(project_slug: &str) -> String {
    let slug = project_slug.trim().to_lowercase();
    if slug.is_empty() {
        return format!("devforge-app-{}", uuid::Uuid::new_v4());
    }
    format!("devforge-app-{}", slug)
}

const CALLBACK_PATHS: [&str; 6] = [
    "/api/auth/callback/pocket-id",
    "/api/auth/callback/pocket-id/",
    "/api/auth/callback/oidc",
    "/api/auth/callback/oidc/",
    "/oauth2/callback",
    "/oauth2/callback/",
];

fn callback_urls_for_origin(origin: &str) -> Vec<String> {
    CALLBACK_PATHS
        .iter()
        .map(|path| format!("{origin}{path}"))
        .collect()
}

/// Construit les callback URLs précis pour un projet donné.
/// Inclut les variantes hostname (*.briseteia.me legacy, www.) pour couvrir les routes Traefik.
pub fn project_callback_urls(project: &Project) -> Vec<String> {
    let mut urls = Vec::new();

    if let Some(prod_url) = project.production_url.as_deref() {
        let origin = normalize_origin(prod_url);
        if !origin.is_empty() {
            let origins = derive_callback_origins(&origin);
            for base in &origins {
                urls.extend(callback_urls_for_origin(base));
            }
        }
    }

    urls
}

/// Host exact d’un domaine attaché. Ignore les wildcards et les hôtes invalides.
pub fn exact_attached_host(raw: &str) -> Option<String> {
    let mut host = raw.trim().to_lowercase();
    if let Some(rest) = host.strip_prefix("https://") {
        host = rest.to_string();
    } else if let Some(rest) = host.strip_prefix("http://") {
        host = rest.to_string();
    }
    let host = host
        .split('/')
        .next()
        .unwrap_or("")
        .split('?')
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches('.')
        .to_string();
    if host.is_empty() || host.contains('*') || !host.contains('.') {
        return None;
    }
    if host.contains(':') || host.contains(' ') || host.starts_with('.') || host.contains("..") {
        return None;
    }
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return None;
    }
    Some(host)
}

/// Callbacks HTTPS pour un alias : hôte exact uniquement, sans origine dérivée.
pub fn attached_host_callback_urls(fqdn: &str) -> Vec<String> {
    let Some(host) = exact_attached_host(fqdn) else {
        return Vec::new();
    };
    callback_urls_for_origin(&format!("https://{host}"))
}

fn dedupe_urls(urls: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(urls.len());
    for url in urls {
        if seen.insert(url.clone()) {
            out.push(url);
        }
    }
    out
}

async fn load_attached_hosts(
    pool: &sqlx::PgPool,
    project_uuid: &str,
) -> Result<Vec<String>, String> {
    sqlx::query_as::<_, (String,)>(
        "SELECT fqdn FROM project_domains WHERE project_uuid = $1 ORDER BY fqdn",
    )
    .bind(project_uuid)
    .fetch_all(pool)
    .await
    .map(|rows| rows.into_iter().map(|(fqdn,)| fqdn).collect())
    .map_err(|e| format!("Impossible de lister les domaines du projet: {e}"))
}

/// Origine de la preview atelier : `https://dev-{8 premiers caractères uuid}.{wildcard}`.
pub fn preview_origin(project_uuid: &str, wildcard_domain: &str) -> Option<String> {
    let domain = wildcard_domain
        .trim()
        .trim_start_matches('.')
        .to_lowercase();
    if domain.is_empty() || project_uuid.len() < 8 {
        return None;
    }
    let short: String = project_uuid.chars().take(8).collect();
    Some(format!("https://dev-{short}.{domain}"))
}

pub fn preview_callback_urls(project_uuid: &str, wildcard_domain: &str) -> Vec<String> {
    let Some(origin) = preview_origin(project_uuid, wildcard_domain) else {
        return Vec::new();
    };
    vec![
        format!("{origin}/api/auth/callback/pocket-id"),
        format!("{origin}/api/auth/callback/pocket-id/"),
        format!("{origin}/api/auth/callback/oidc"),
        format!("{origin}/api/auth/callback/oidc/"),
        format!("{origin}/oauth2/callback"),
        format!("{origin}/oauth2/callback/"),
    ]
}

/// Callbacks production + preview atelier + domaines attachés au projet.
/// Si le listing des domaines échoue, renvoie une erreur pour ne pas pousser une liste réduite.
pub async fn all_callback_urls(
    pool: &sqlx::PgPool,
    project: &Project,
) -> Result<Vec<String>, String> {
    let mut urls = project_callback_urls(project);
    let domain =
        crate::user_prefs::effective_wildcard_for_workspace(pool, &project.workspace_uuid).await;
    if !domain.is_empty() {
        urls.extend(preview_callback_urls(&project.uuid, &domain));
    }
    urls.extend(dev_env_callback_urls(project));
    for host in load_attached_hosts(pool, &project.uuid).await? {
        urls.extend(attached_host_callback_urls(&host));
    }
    Ok(dedupe_urls(urls))
}

/// Callbacks de l'environnement dev (`dev-…` / `dev.…`) quand il est activé.
pub fn dev_env_callback_urls(project: &Project) -> Vec<String> {
    if project
        .dev_branch
        .as_deref()
        .unwrap_or("")
        .trim()
        .is_empty()
    {
        return Vec::new();
    }
    let Some(origin) = crate::dev_env::dev_url_for(project) else {
        return Vec::new();
    };
    [
        "/api/auth/callback/pocket-id",
        "/api/auth/callback/pocket-id/",
        "/api/auth/callback/oidc",
        "/api/auth/callback/oidc/",
        "/oauth2/callback",
        "/oauth2/callback/",
    ]
    .iter()
    .map(|p| format!("{origin}{p}"))
    .collect()
}

/// Crée ou met à jour le client OIDC Pocket ID du projet.
/// `refresh_callbacks` force la mise à jour des URLs (deploy, changement d'URL).
/// Retourne true si un appel Pocket ID a eu lieu.
pub async fn sync_project_oidc_client(
    pool: &sqlx::PgPool,
    project: &Project,
    refresh_callbacks: bool,
) -> Result<bool, String> {
    let settings = load_sso_settings(pool).await;
    if !settings.is_pocket_id() || settings.sso_pocket_id_api_token.trim().is_empty() {
        return Ok(false);
    }
    if all_callback_urls(pool, project).await?.is_empty() {
        return Ok(false);
    }
    let existing = load_project_oidc_client(pool, &project.uuid).await;
    if existing.is_some() && !refresh_callbacks {
        return Ok(false);
    }
    provision_project_oidc_client(pool, project, false)
        .await
        .map(|_| true)
        .map_err(|e| e.message)
}

/// Met à jour les callbacks d’un client dédié déjà provisionné.
/// Ne crée pas de client et ne tourne pas le secret.
pub async fn refresh_dedicated_client_callbacks(
    pool: &sqlx::PgPool,
    project_uuid: &str,
) -> Result<bool, String> {
    let project = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE uuid = $1")
        .bind(project_uuid)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "projet introuvable".to_string())?;
    if load_project_oidc_client(pool, project_uuid).await.is_none() {
        return Ok(false);
    }
    sync_project_oidc_client(pool, &project, true).await
}

/// Dérive les origines alternatives pour callbacks OIDC (legacy *.briseteia.me, www.).
fn derive_callback_origins(origin: &str) -> Vec<String> {
    let mut origins = vec![origin.to_string()];

    if let Some(host) = extract_host(origin) {
        // Si *.jeser.app → ajouter *.briseteia.me legacy
        if host.ends_with(".jeser.app") {
            if let Some(prefix) = host.strip_suffix(".jeser.app") {
                let legacy = format!("https://{}.briseteia.me", prefix);
                origins.push(legacy);
            }
        }

        // Si domaine apex (pas de sous-domaine sauf www) → ajouter variante www.
        if !host.starts_with("www.") && is_apex_domain(&host) {
            let with_www = origin.replace(&format!("://{}", host), &format!("://www.{}", host));
            if with_www != origin {
                origins.push(with_www);
            }
        }
        // Si commence par www. → ajouter variante sans www.
        if let Some(without_www) = host.strip_prefix("www.") {
            let no_www = origin.replace(&format!("://{}", host), &format!("://{}", without_www));
            if no_www != origin {
                origins.push(no_www);
            }
        }
    }

    origins
}

fn extract_host(origin: &str) -> Option<&str> {
    let after_scheme = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))?;
    after_scheme.split('/').next()
}

fn is_apex_domain(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    // Apex = exactement 2 segments (example.com) ou 3 si dernier est TLD composé (.co.uk)
    parts.len() == 2 || (parts.len() == 3 && parts[1].len() <= 3)
}

fn normalize_origin(url: &str) -> String {
    let raw = url.trim();
    if raw.is_empty() {
        return String::new();
    }

    let (scheme, rest) = if let Some(r) = raw.strip_prefix("https://") {
        ("https", r)
    } else if let Some(r) = raw.strip_prefix("http://") {
        ("http", r)
    } else {
        ("https", raw)
    };

    let hostport = rest
        .split('/')
        .next()
        .unwrap_or("")
        .split('?')
        .next()
        .unwrap_or("")
        .trim();

    if hostport.is_empty() {
        return String::new();
    }

    format!("{}://{}", scheme, hostport)
}

/// Provisionne ou met à jour le client OIDC dédié pour ce projet.
pub async fn provision_project_oidc_client(
    pool: &sqlx::PgPool,
    project: &Project,
    force_new_secret: bool,
) -> Result<ProvisionProjectResult, pocket_id::PocketIdError> {
    let settings = load_sso_settings(pool).await;

    if !settings.is_pocket_id() {
        return Err(pocket_id::PocketIdError {
            message: "Le provider OIDC doit être pocket_id".into(),
            status: None,
        });
    }

    let issuer = settings.issuer();
    if issuer.is_empty() {
        return Err(pocket_id::PocketIdError {
            message: "URL Pocket ID non configurée".into(),
            status: None,
        });
    }

    let api_token = settings.sso_pocket_id_api_token.trim();
    if api_token.is_empty() {
        return Err(pocket_id::PocketIdError {
            message: "Token API Pocket ID manquant".into(),
            status: None,
        });
    }

    let client_id = derive_client_id(&project.slug);
    let callbacks =
        all_callback_urls(pool, project)
            .await
            .map_err(|message| pocket_id::PocketIdError {
                message,
                status: None,
            })?;

    if callbacks.is_empty() {
        return Err(pocket_id::PocketIdError {
            message: "URL de production ou domaine wildcard requis pour générer les callbacks"
                .into(),
            status: None,
        });
    }

    let existing_client = load_project_oidc_client(pool, &project.uuid).await;
    let need_secret = force_new_secret || existing_client.is_none();

    let production_origin = normalize_origin(project.production_url.as_deref().unwrap_or(""));
    let domain =
        crate::user_prefs::effective_wildcard_for_workspace(pool, &project.workspace_uuid).await;
    let preview = if domain.is_empty() {
        String::new()
    } else {
        preview_origin(&project.uuid, &domain).unwrap_or_default()
    };
    let launch_owned = if !production_origin.is_empty() {
        production_origin.clone()
    } else {
        preview
    };
    let launch_url = if launch_owned.is_empty() {
        None
    } else {
        Some(launch_owned.as_str())
    };

    let logo = if !production_origin.is_empty() {
        Some(format!("{}/favicon.ico", production_origin))
    } else {
        None
    };
    let branding = pocket_id::BrandingUrls {
        logo_url: logo.clone(),
        dark_logo_url: logo.clone(),
        background_url: None,
        email_logo_url: logo.clone(),
        default_profile_picture_url: logo,
    };

    let client_name = &project.name;
    let client_description = format!("OIDC client for {}", project.name);

    let result = pocket_id::provision_oidc_client(
        issuer,
        api_token,
        &client_id,
        client_name,
        &client_description,
        &callbacks,
        launch_url,
        need_secret,
        &branding,
        existing_client.is_none(),
    )
    .await?;

    let client_secret = if let Some(secret) = result.client_secret {
        secret
    } else if let Some(existing) = existing_client {
        existing.client_secret
    } else {
        return Err(pocket_id::PocketIdError {
            message: "Impossible de récupérer le client_secret".into(),
            status: None,
        });
    };

    let now = Utc::now().to_rfc3339();

    sqlx::query(
        r#"INSERT INTO project_oidc_clients 
           (project_uuid, client_id, client_secret, created_at, updated_at)
           VALUES ($1, $2, $3, $4, $5)
           ON CONFLICT(project_uuid) DO UPDATE SET
             client_id = excluded.client_id,
             client_secret = excluded.client_secret,
             updated_at = excluded.updated_at"#,
    )
    .bind(&project.uuid)
    .bind(&result.client_id)
    .bind(&client_secret)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await
    .map_err(|e| pocket_id::PocketIdError {
        message: format!("Erreur DB: {}", e),
        status: None,
    })?;

    Ok(ProvisionProjectResult {
        client_id: result.client_id,
        created_client: result.created_client,
        created_secret: result.created_secret,
        callbacks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_derive_client_id() {
        assert_eq!(derive_client_id("my-app"), "devforge-app-my-app");
        assert_eq!(derive_client_id("MyApp"), "devforge-app-myapp");
        assert!(derive_client_id("").starts_with("devforge-app-"));
    }

    #[test]
    fn test_normalize_origin() {
        assert_eq!(
            normalize_origin("https://example.com/path"),
            "https://example.com"
        );
        assert_eq!(
            normalize_origin("http://example.com:3000"),
            "http://example.com:3000"
        );
        assert_eq!(normalize_origin("example.com"), "https://example.com");
        assert_eq!(normalize_origin(""), "");
    }

    #[test]
    fn test_project_callback_urls() {
        let project = Project {
            id: 1,
            uuid: "test".into(),
            name: "Test".into(),
            slug: "test".into(),
            status: "live".into(),
            git_repository: None,
            git_branch: None,
            server_id: None,
            workdir: None,
            test_command: None,
            production_url: Some("https://app.example.com".into()),
            workspace_uuid: "".into(),
            build_pack: "nixpacks".into(),
            port: 3000,
            is_static: 0,
            is_sso_protected: None,
            has_own_user_system: None,
            publish_directory: None,
            base_directory: "/".into(),
            docker_compose_location: None,
            dockerfile_path: None,
            docker_build_context: None,
            auto_deploy: 1,
            gpu_nvidia: 0,
            gpu_dri: 0,
            volumes_json: "[]".into(),
            runtime_json: "{}".into(),
            domain_apex: "".into(),
            dev_branch: None,
            created_at: "".into(),
            updated_at: "".into(),
        };

        let urls = project_callback_urls(&project);
        assert!(urls.contains(&"https://app.example.com/api/auth/callback/pocket-id".into()));
        assert!(urls.contains(&"https://app.example.com/oauth2/callback".into()));
    }

    #[test]
    fn test_preview_callback_urls() {
        let urls = preview_callback_urls("abcdef12-3456-7890", "apps.example.com");
        assert!(urls
            .contains(&"https://dev-abcdef12.apps.example.com/api/auth/callback/pocket-id".into()));
        assert!(preview_callback_urls("short", "apps.example.com").is_empty());
        assert!(preview_origin("abcdef12-3456", "").is_none());
    }

    #[test]
    fn test_derive_callback_origins_jeser_app() {
        let origins = derive_callback_origins("https://sonozz.jeser.app");
        assert_eq!(origins.len(), 2);
        assert!(origins.contains(&"https://sonozz.jeser.app".into()));
        assert!(origins.contains(&"https://sonozz.briseteia.me".into()));
    }

    #[test]
    fn test_derive_callback_origins_apex_domain() {
        let origins = derive_callback_origins("https://example.com");
        assert!(origins.len() >= 2);
        assert!(origins.contains(&"https://example.com".into()));
        assert!(origins.contains(&"https://www.example.com".into()));
    }

    #[test]
    fn test_derive_callback_origins_with_www() {
        let origins = derive_callback_origins("https://www.example.com");
        assert!(origins.len() >= 2);
        assert!(origins.contains(&"https://www.example.com".into()));
        assert!(origins.contains(&"https://example.com".into()));
    }

    #[test]
    fn test_extract_host() {
        assert_eq!(extract_host("https://example.com"), Some("example.com"));
        assert_eq!(
            extract_host("https://sub.example.com"),
            Some("sub.example.com")
        );
        assert_eq!(
            extract_host("https://example.com/path"),
            Some("example.com")
        );
        assert_eq!(
            extract_host("http://localhost:3000"),
            Some("localhost:3000")
        );
    }

    #[test]
    fn test_is_apex_domain() {
        assert!(is_apex_domain("example.com"));
        assert!(is_apex_domain("example.co.uk"));
        assert!(!is_apex_domain("sub.example.com"));
        assert!(!is_apex_domain("www.example.com"));
    }

    fn sample_project(uuid: &str, production_url: Option<&str>) -> Project {
        Project {
            id: 1,
            uuid: uuid.into(),
            name: "Popcornn".into(),
            slug: "popcornn".into(),
            status: "live".into(),
            git_repository: None,
            git_branch: None,
            server_id: None,
            workdir: None,
            test_command: None,
            production_url: production_url.map(|s| s.to_string()),
            workspace_uuid: "".into(),
            build_pack: "nixpacks".into(),
            port: 3000,
            is_static: 0,
            is_sso_protected: None,
            has_own_user_system: None,
            publish_directory: None,
            base_directory: "/".into(),
            docker_compose_location: None,
            dockerfile_path: None,
            docker_build_context: None,
            auto_deploy: 1,
            gpu_nvidia: 0,
            gpu_dri: 0,
            volumes_json: "[]".into(),
            runtime_json: "{}".into(),
            domain_apex: "".into(),
            dev_branch: None,
            created_at: "".into(),
            updated_at: "".into(),
        }
    }

    #[test]
    fn attached_alias_uses_exact_host_without_derived_origins() {
        let urls = attached_host_callback_urls("popcornn.jeser.app");
        assert!(urls.contains(&"https://popcornn.jeser.app/api/auth/callback/pocket-id".into()));
        assert!(urls.contains(&"https://popcornn.jeser.app/oauth2/callback".into()));
        assert!(!urls.iter().any(|u| u.contains("briseteia.me")));
        assert!(!urls.iter().any(|u| u.contains("www.")));
    }

    #[test]
    fn attached_alias_skips_invalid_and_wildcard_hosts() {
        assert!(attached_host_callback_urls("*.jeser.app").is_empty());
        assert!(attached_host_callback_urls("*").is_empty());
        assert!(attached_host_callback_urls("localhost").is_empty());
        assert!(attached_host_callback_urls("").is_empty());
        assert!(attached_host_callback_urls("bad host.com").is_empty());
        assert_eq!(
            exact_attached_host("HTTPS://Popcornn.App/path"),
            Some("popcornn.app".into())
        );
    }

    #[test]
    fn production_callbacks_keep_derived_origins() {
        let project = sample_project("p1", Some("https://popcornn.jeser.app"));
        let urls = project_callback_urls(&project);
        assert!(urls.contains(&"https://popcornn.jeser.app/api/auth/callback/pocket-id".into()));
        assert!(urls.contains(&"https://popcornn.briseteia.me/api/auth/callback/pocket-id".into()));
    }

    async fn test_pool() -> sqlx::PgPool {
        let pool = devforge_database::ephemeral_pg().await;
        crate::db::migrate(&pool).await.unwrap();
        pool
    }

    async fn insert_project(pool: &sqlx::PgPool, uuid: &str, slug: &str, production_url: &str) {
        sqlx::query(
            "INSERT INTO projects (uuid, name, slug, production_url, created_at, updated_at) VALUES ($1, $2, $3, $4, 't', 't')",
        )
        .bind(uuid)
        .bind(slug)
        .bind(slug)
        .bind(production_url)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn insert_domain(pool: &sqlx::PgPool, id: &str, project_uuid: &str, fqdn: &str) {
        sqlx::query(
            "INSERT INTO project_domains (id, project_uuid, fqdn, tls, status) VALUES ($1, $2, $3, 1, 'active')",
        )
        .bind(id)
        .bind(project_uuid)
        .bind(fqdn)
        .execute(pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn all_callback_urls_include_attached_domains_of_same_project() {
        let pool = test_pool().await;
        insert_project(&pool, "proj-a", "popcornn", "https://popcornn.app").await;
        insert_project(&pool, "proj-b", "other", "https://other.example.com").await;
        insert_domain(&pool, "d1", "proj-a", "popcornn.app").await;
        insert_domain(&pool, "d2", "proj-a", "popcornn.jeser.app").await;
        insert_domain(&pool, "d3", "proj-a", "*.wild.example.com").await;
        insert_domain(&pool, "d4", "proj-b", "stolen.example.com").await;

        let project = sample_project("proj-a", Some("https://popcornn.app"));
        let urls = all_callback_urls(&pool, &project).await.unwrap();

        assert!(urls.contains(&"https://popcornn.app/api/auth/callback/pocket-id".into()));
        assert!(urls.contains(&"https://www.popcornn.app/api/auth/callback/pocket-id".into()));
        assert!(urls.contains(&"https://popcornn.jeser.app/api/auth/callback/pocket-id".into()));
        assert!(!urls.iter().any(|u| u.contains("briseteia.me")));
        assert!(!urls.iter().any(|u| u.contains("stolen.example.com")));
        assert!(!urls.iter().any(|u| u.contains('*')));
        let pocket: Vec<_> = urls
            .iter()
            .filter(|u| u.as_str() == "https://popcornn.app/api/auth/callback/pocket-id")
            .collect();
        assert_eq!(pocket.len(), 1);
    }

    #[tokio::test]
    async fn listing_domains_failure_does_not_return_reduced_callbacks() {
        let pool = test_pool().await;
        insert_project(&pool, "proj-a", "popcornn", "https://popcornn.app").await;
        seed_pocket_id(&pool, "http://127.0.0.1:9").await;
        sqlx::query("DROP TABLE project_domains")
            .execute(&pool)
            .await
            .unwrap();
        let project = sample_project("proj-a", Some("https://popcornn.app"));
        let err = all_callback_urls(&pool, &project).await.unwrap_err();
        assert!(err.contains("domaines"));
        let sync_err = sync_project_oidc_client(&pool, &project, true)
            .await
            .unwrap_err();
        assert!(sync_err.contains("domaines"));
    }

    async fn seed_pocket_id(pool: &sqlx::PgPool, pocket_url: &str) {
        sqlx::query(
            r#"UPDATE instance_settings SET
                 sso_oidc_provider = 'pocket_id',
                 sso_pocket_id_url = $1,
                 sso_pocket_id_api_token = 'pk_test',
                 sso_apps_client_id = 'devforge'
               WHERE id = 1"#,
        )
        .bind(pocket_url)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn insert_dedicated_client(pool: &sqlx::PgPool, project_uuid: &str) {
        sqlx::query(
            "INSERT INTO project_oidc_clients (project_uuid, client_id, client_secret, created_at, updated_at) VALUES ($1, 'devforge-app-popcornn', 'secret-keep', 't', 't')",
        )
        .bind(project_uuid)
        .execute(pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn refresh_without_dedicated_client_does_not_create_one() {
        let pool = test_pool().await;
        insert_project(&pool, "proj-a", "popcornn", "https://popcornn.app").await;
        let server = wiremock::MockServer::start().await;
        seed_pocket_id(&pool, &server.uri()).await;
        let updated = refresh_dedicated_client_callbacks(&pool, "proj-a")
            .await
            .unwrap();
        assert!(!updated);
        assert!(load_project_oidc_client(&pool, "proj-a").await.is_none());
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn refresh_dedicated_client_updates_alias_callbacks_without_rotating_secret() {
        let pool = test_pool().await;
        insert_project(&pool, "proj-a", "popcornn", "https://popcornn.app").await;
        insert_domain(&pool, "d1", "proj-a", "popcornn.app").await;
        insert_domain(&pool, "d2", "proj-a", "popcornn.jeser.app").await;
        insert_dedicated_client(&pool, "proj-a").await;

        let server = wiremock::MockServer::start().await;
        seed_pocket_id(&pool, &server.uri()).await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/api/oidc/clients/devforge-app-popcornn",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"id": "pid-1"})),
            )
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("PUT"))
            .and(wiremock::matchers::path("/api/oidc/clients/pid-1"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;

        let updated = refresh_dedicated_client_callbacks(&pool, "proj-a")
            .await
            .unwrap();
        assert!(updated);

        let reqs = server.received_requests().await.unwrap();
        assert!(reqs.iter().all(|r| r.method.as_str() != "POST"));
        let put = reqs
            .iter()
            .find(|r| r.method.as_str() == "PUT")
            .expect("PUT client");
        let body: serde_json::Value = serde_json::from_slice(&put.body).unwrap();
        let callbacks = body["callbackURLs"].as_array().unwrap();
        let callbacks: Vec<&str> = callbacks.iter().filter_map(|v| v.as_str()).collect();
        assert!(callbacks.contains(&"https://popcornn.app/api/auth/callback/pocket-id"));
        assert!(callbacks.contains(&"https://popcornn.jeser.app/api/auth/callback/pocket-id"));

        let stored = load_project_oidc_client(&pool, "proj-a").await.unwrap();
        assert_eq!(stored.client_secret, "secret-keep");
    }

    #[tokio::test]
    async fn detach_alias_refresh_drops_its_callbacks() {
        let pool = test_pool().await;
        insert_project(&pool, "proj-a", "popcornn", "https://popcornn.app").await;
        insert_domain(&pool, "d1", "proj-a", "popcornn.app").await;
        insert_dedicated_client(&pool, "proj-a").await;

        let server = wiremock::MockServer::start().await;
        seed_pocket_id(&pool, &server.uri()).await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/api/oidc/clients/devforge-app-popcornn",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"id": "pid-1"})),
            )
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("PUT"))
            .and(wiremock::matchers::path("/api/oidc/clients/pid-1"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;

        refresh_dedicated_client_callbacks(&pool, "proj-a")
            .await
            .unwrap();
        let reqs = server.received_requests().await.unwrap();
        let put = reqs
            .iter()
            .find(|r| r.method.as_str() == "PUT")
            .expect("PUT client");
        let body: serde_json::Value = serde_json::from_slice(&put.body).unwrap();
        let callbacks = body["callbackURLs"].as_array().unwrap();
        assert!(!callbacks
            .iter()
            .any(|v| { v.as_str().unwrap_or("").contains("popcornn.jeser.app") }));
        assert!(callbacks
            .iter()
            .any(|v| { v.as_str() == Some("https://popcornn.app/api/auth/callback/pocket-id") }));
    }

    #[tokio::test]
    async fn pocket_id_failure_is_returned_by_refresh() {
        let pool = test_pool().await;
        insert_project(&pool, "proj-a", "popcornn", "https://popcornn.app").await;
        insert_dedicated_client(&pool, "proj-a").await;
        let server = wiremock::MockServer::start().await;
        seed_pocket_id(&pool, &server.uri()).await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let err = refresh_dedicated_client_callbacks(&pool, "proj-a")
            .await
            .unwrap_err();
        assert!(!err.is_empty());
    }
}
