use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogField {
    pub key: String,
    pub label: String,
    pub placeholder: Option<String>,
    pub secret: bool,
    pub required: bool,
    pub help: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetupSection {
    /// Titre = libellé exact de la section dans le dashboard (ex. « Autorisations »).
    pub title: String,
    /// Contenu court, une consigne par ligne.
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogPreset {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub docs_url: Option<String>,
    pub default_url: Option<String>,
    pub fields: Vec<CatalogField>,
    /// e.g. "database" — enables resource linking UI
    pub resource_kind: Option<String>,
    pub popular: bool,
    /// Chemin court vers l’écran de config (au-dessus des sections).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_intro: Option<String>,
    /// Sections alignées sur l’UI du fournisseur (une carte = un bloc du formulaire).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_sections: Option<Vec<SetupSection>>,
    /// Texte d’aide du modal « Tools MCP » (spécifique au preset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools_help: Option<String>,
    /// Mode d'authentification requis pour tools/list : "token" (Bearer API OK), "oauth" (token ne suffit pas), "self_hosted" (URL requise)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_mode: Option<String>,
}

fn section(title: &str, body: &str) -> SetupSection {
    SetupSection {
        title: title.into(),
        body: body.into(),
    }
}

fn field(
    key: &str,
    label: &str,
    secret: bool,
    required: bool,
    placeholder: Option<&str>,
    help: Option<&str>,
) -> CatalogField {
    CatalogField {
        key: key.into(),
        label: label.into(),
        placeholder: placeholder.map(str::to_string),
        secret,
        required,
        help: help.map(str::to_string),
    }
}

/// Catalogue MCP / intégrations utiles pour DevForge.
pub fn catalog() -> Vec<CatalogPreset> {
    vec![
        CatalogPreset {
            id: "turso".into(),
            name: "Turso".into(),
            description:
                "Bases libSQL edge. Liste tes DBs et relie-les à un projet (env DATABASE_URL)."
                    .into(),
            category: "database".into(),
            docs_url: Some("https://docs.turso.tech/integrations/mcp".into()),
            // Hosted MCP Turso (OAuth). L’ancien host mcp.turso.tech ne résout plus.
            // Le token Platform sert surtout à lier des DBs via l’API Turso (resources).
            default_url: Some("https://mcp.turso.ai/mcp".into()),
            fields: vec![
                field(
                    "api_token",
                    "Platform API Token (optionnel)",
                    true,
                    false,
                    Some("eyJ…"),
                    Some(
                        "Turso → Account → API Tokens. Sert uniquement à lister/lier les DBs (resources). OAuth recommandé pour usage interactif.",
                    ),
                ),
                field(
                    "org",
                    "Organization slug",
                    false,
                    true,
                    Some("mon-org"),
                    Some("Slug affiché dans le dashboard Turso"),
                ),
            ],
            resource_kind: Some("database".into()),
            popular: true,
            setup_intro: Some(
                "OAuth recommandé — connexion directe avec ton compte Turso."
                    .into(),
            ),
            setup_sections: None,
            tools_help: Some(
                "Le serveur Turso hébergé exige OAuth. Clique sur « Se connecter avec OAuth » ci-dessous pour autoriser l'accès aux tools MCP."
                    .into(),
            ),
                    auth_mode: Some("oauth".into()),
        },
        CatalogPreset {
            id: "cloudflare".into(),
            name: "Cloudflare".into(),
            description:
                "DNS, Tunnel, Workers, R2 — MCP officiel. OAuth recommandé, API token pour CI/CD."
                    .into(),
            category: "infrastructure".into(),
            docs_url: Some(
                "https://developers.cloudflare.com/agents/model-context-protocol/mcp-servers-for-cloudflare/"
                    .into(),
            ),
            default_url: Some("https://mcp.cloudflare.com/mcp".into()),
            fields: vec![
                field(
                    "api_token",
                    "API Token (optionnel)",
                    true,
                    false,
                    Some("cfat_…"),
                    Some(
                        "Optionnel. Pour CI/CD ou automation. Mon profil → Jetons API → Créer un jeton personnalisé. OAuth recommandé pour usage interactif.",
                    ),
                ),
                field(
                    "account_id",
                    "Account ID (optionnel)",
                    false,
                    false,
                    Some("32 hex chars"),
                    Some(
                        "Optionnel avec OAuth. Dashboard Cloudflare → barre latérale droite / aperçu du compte.",
                    ),
                ),
                field(
                    "url",
                    "URL MCP",
                    false,
                    false,
                    Some("https://mcp.cloudflare.com/mcp"),
                    Some("Laisser la valeur par défaut sauf MCP self-host."),
                ),
            ],
            resource_kind: None,
            popular: true,
            setup_intro: Some(
                "OAuth recommandé — connexion directe avec ton compte Cloudflare."
                    .into(),
            ),
            setup_sections: None,
            tools_help: Some(
                "OAuth supporté. Le MCP hébergé Cloudflare utilise principalement OAuth. API Token en fallback pour CI/CD."
                    .into(),
            ),
                    auth_mode: Some("oauth".into()),
        },
        CatalogPreset {
            id: "vercel".into(),
            name: "Vercel".into(),
            description: "Déploiements, projets et domaines — MCP officiel Vercel (OAuth)."
                .into(),
            category: "infrastructure".into(),
            docs_url: Some("https://vercel.com/docs/agent-resources/vercel-mcp".into()),
            default_url: Some("https://mcp.vercel.com".into()),
            fields: vec![
                field(
                    "api_token",
                    "Access Token (optionnel)",
                    true,
                    false,
                    Some("…"),
                    Some("Le MCP hébergé utilise surtout OAuth ; un token API peut ne pas suffire pour tools/list."),
                ),
                field(
                    "team_id",
                    "Team ID (optionnel)",
                    false,
                    false,
                    Some("team_…"),
                    None,
                ),
                field(
                    "url",
                    "URL MCP",
                    false,
                    false,
                    Some("https://mcp.vercel.com"),
                    Some("Pas de suffixe /mcp — endpoint officiel Vercel"),
                ),
            ],
            resource_kind: None,
            popular: true,
            setup_intro: Some(
                "OAuth recommandé — connexion directe avec ton compte Vercel."
                    .into(),
            ),
            setup_sections: None,
            tools_help: Some(
                "Le serveur Vercel hébergé exige OAuth. Clique sur « Se connecter avec OAuth » ci-dessous pour autoriser l'accès aux tools MCP."
                    .into(),
            ),
                    auth_mode: Some("oauth".into()),
        },
        CatalogPreset {
            id: "supabase".into(),
            name: "Supabase".into(),
            description: "Postgres, Auth et Storage — MCP officiel Supabase (OAuth).".into(),
            category: "database".into(),
            docs_url: Some("https://supabase.com/docs/guides/getting-started/mcp".into()),
            default_url: Some("https://mcp.supabase.com/mcp".into()),
            fields: vec![
                field(
                    "project_ref",
                    "Project ref (optionnel)",
                    false,
                    false,
                    Some("abcdefghijklmnop"),
                    Some("Optionnel. Pour CI, ajoute ?project_ref= à l'URL"),
                ),
                field(
                    "access_token",
                    "Personal Access Token (optionnel)",
                    true,
                    false,
                    Some("sbp_…"),
                    Some("Optionnel. Pour CI uniquement. Supabase → Account → Access Tokens. OAuth recommandé pour usage interactif."),
                ),
                field(
                    "url",
                    "URL MCP",
                    false,
                    false,
                    Some("https://mcp.supabase.com/mcp"),
                    Some("Endpoint hébergé Supabase"),
                ),
            ],
            resource_kind: Some("database".into()),
            popular: true,
            setup_intro: Some(
                "OAuth recommandé — connexion directe avec ton compte Supabase."
                    .into(),
            ),
            setup_sections: None,
            tools_help: Some(
                "OAuth supporté. Le MCP hébergé Supabase utilise OAuth 2.1 avec Dynamic Client Registration. PAT en fallback pour CI."
                    .into(),
            ),
                    auth_mode: Some("oauth".into()),
        },
        CatalogPreset {
            id: "neon".into(),
            name: "Neon".into(),
            description: "Postgres serverless — MCP officiel Neon (OAuth).".into(),
            category: "database".into(),
            docs_url: Some("https://neon.tech/docs/ai/neon-mcp-server".into()),
            default_url: Some("https://mcp.neon.tech/mcp".into()),
            fields: vec![
                field(
                    "api_key",
                    "API Key (optionnel)",
                    true,
                    false,
                    Some("napi_…"),
                    Some("Optionnel. Pour CI uniquement. Neon Console → Account → API Keys. OAuth recommandé pour usage interactif."),
                ),
                field(
                    "url",
                    "URL MCP",
                    false,
                    false,
                    Some("https://mcp.neon.tech/mcp"),
                    Some("Streamable HTTP ; fallback SSE : https://mcp.neon.tech/sse"),
                ),
            ],
            resource_kind: Some("database".into()),
            popular: true,
            setup_intro: Some(
                "OAuth recommandé — connexion directe avec ton compte Neon."
                    .into(),
            ),
            setup_sections: None,
            tools_help: Some(
                "OAuth supporté. Le MCP hébergé Neon utilise OAuth 2.1 avec découverte automatique. API Key en fallback pour CI."
                    .into(),
            ),
                    auth_mode: Some("oauth".into()),
        },
        CatalogPreset {
            id: "upstash".into(),
            name: "Upstash".into(),
            description: "Redis / QStash Upstash.".into(),
            category: "database".into(),
            docs_url: Some("https://upstash.com/docs".into()),
            default_url: None,
            fields: vec![
                field(
                    "api_key",
                    "API Key",
                    true,
                    true,
                    Some("…"),
                    Some("Upstash Console → Account → API Keys"),
                ),
                field(
                    "email",
                    "Account email",
                    false,
                    true,
                    Some("you@example.com"),
                    None,
                ),
                field(
                    "url",
                    "URL MCP (optionnel)",
                    false,
                    false,
                    Some("http://127.0.0.1:3900/mcp"),
                    None,
                ),
            ],
            resource_kind: None,
            popular: false,
        setup_intro: None,
            setup_sections: None,
            tools_help: Some(
                "Serveur MCP self-hosted requis (pas d'endpoint hébergé officiel). Configure l'URL MCP locale ou distante."
                    .into(),
            ),
                    auth_mode: Some("self_hosted".into()),
        },
        CatalogPreset {
            id: "slack".into(),
            name: "Slack".into(),
            description: "Notifications, canaux et tools Slack — MCP officiel hébergé ou self-host.".into(),
            category: "messaging".into(),
            docs_url: Some("https://docs.slack.dev/ai/slack-mcp-server/".into()),
            default_url: Some("https://mcp.slack.com/mcp".into()),
            fields: vec![
                field(
                    "client_id",
                    "Client ID (OAuth Slack App)",
                    false,
                    true,
                    Some("1601185624273.8899143856786"),
                    Some("Requis pour OAuth. Crée une Slack App sur api.slack.com/apps, puis récupère le Client ID dans Basic Information."),
                ),
                field(
                    "client_secret",
                    "Client Secret (OAuth Slack App)",
                    true,
                    true,
                    Some("…"),
                    Some("Requis pour OAuth. Slack App → Basic Information → Client Secret. Garde-le secret !"),
                ),
                field(
                    "bot_token",
                    "Bot User OAuth Token (optionnel, self-host)",
                    true,
                    false,
                    Some("xoxb-…"),
                    Some("Optionnel. Pour self-host uniquement (sans OAuth). Slack App → OAuth & Permissions."),
                ),
                field(
                    "url",
                    "URL MCP",
                    false,
                    false,
                    Some("https://mcp.slack.com/mcp"),
                    Some("MCP officiel hébergé (OAuth) ou ton serveur self-host"),
                ),
            ],
            resource_kind: None,
            popular: true,
            setup_intro: Some(
                "⚠️ OAuth requis : Le MCP Slack exige une Slack App avec Client ID + Secret pré-enregistrés. Pas de Dynamic Client Registration supporté. Crée une app sur api.slack.com/apps avec les scopes user OAuth, puis renseigne Client ID et Client Secret ci-dessous."
                    .into(),
            ),
            setup_sections: Some(vec![
                section(
                    "1. Créer une Slack App",
                    "Visite api.slack.com/apps → Create New App → From scratch.\nNomme ton app (ex. « DevForge MCP »), choisis ton workspace.",
                ),
                section(
                    "2. Configurer OAuth & Permissions",
                    "Dans OAuth & Permissions → Redirect URLs, ajoute :\nhttps://web.jeser.app/api/v1/mcp/oauth/callback\n(remplace par ton domaine DevForge public).\n\nDans User Token Scopes, ajoute minimum :\nsearch:read.public, chat:write, channels:history",
                ),
                section(
                    "3. Récupérer Client ID et Secret",
                    "Dans Basic Information → App Credentials :\n• Client ID (ressemble à 1601185624273.8899143856786)\n• Client Secret (clique « Show » pour le révéler)\n\nColle-les dans les champs ci-dessous.",
                ),
            ]),
            tools_help: Some(
                "Le MCP Slack officiel hébergé (https://mcp.slack.com/mcp) exige OAuth avec un client_id + client_secret pré-enregistré d'une Slack App. Clique « Se connecter avec OAuth » ci-dessous après avoir configuré ta Slack App."
                    .into(),
            ),
                    auth_mode: Some("oauth".into()),
        },
        CatalogPreset {
            id: "linear".into(),
            name: "Linear".into(),
            description: "Issues et projets — MCP officiel Linear (OAuth / API key).".into(),
            category: "productivity".into(),
            docs_url: Some("https://linear.app/docs/mcp".into()),
            default_url: Some("https://mcp.linear.app/mcp".into()),
            fields: vec![
                field(
                    "api_key",
                    "API Key (optionnel)",
                    true,
                    false,
                    Some("lin_api_…"),
                    Some("Linear → Settings → API. OAuth recommandé pour le MCP hébergé."),
                ),
                field(
                    "url",
                    "URL MCP",
                    false,
                    false,
                    Some("https://mcp.linear.app/mcp"),
                    Some("Endpoint hébergé Linear"),
                ),
            ],
            resource_kind: None,
            popular: true,
            setup_intro: Some(
                "OAuth recommandé — connexion directe avec ton compte Linear."
                    .into(),
            ),
            setup_sections: None,
            tools_help: Some(
                "Le serveur Linear hébergé exige OAuth. Clique sur « Se connecter avec OAuth » ci-dessous pour autoriser l'accès aux tools MCP."
                    .into(),
            ),
                    auth_mode: Some("oauth".into()),
        },
        CatalogPreset {
            id: "sentry".into(),
            name: "Sentry".into(),
            description: "Erreurs et releases — MCP officiel Sentry (OAuth).".into(),
            category: "observability".into(),
            docs_url: Some("https://docs.sentry.io/product/sentry-mcp/".into()),
            default_url: Some("https://mcp.sentry.dev/mcp".into()),
            fields: vec![
                field(
                    "auth_token",
                    "Auth Token (optionnel)",
                    true,
                    false,
                    Some("sntrys_…"),
                    Some("Le MCP hébergé utilise surtout OAuth."),
                ),
                field("org", "Organization slug", false, true, Some("mon-org"), None),
                field(
                    "url",
                    "URL MCP",
                    false,
                    false,
                    Some("https://mcp.sentry.dev/mcp"),
                    Some("Endpoint hébergé Sentry"),
                ),
            ],
            resource_kind: None,
            popular: true,
            setup_intro: Some(
                "OAuth recommandé — connexion directe avec ton compte Sentry."
                    .into(),
            ),
            setup_sections: None,
            tools_help: Some(
                "Le serveur Sentry hébergé exige OAuth. Clique sur « Se connecter avec OAuth » ci-dessous pour autoriser l'accès aux tools MCP."
                    .into(),
            ),
                    auth_mode: Some("oauth".into()),
        },
        CatalogPreset {
            id: "resend".into(),
            name: "Resend".into(),
            description: "Envoi d’emails transactionnels.".into(),
            category: "messaging".into(),
            docs_url: Some("https://resend.com/docs".into()),
            default_url: None,
            fields: vec![
                field(
                    "api_key",
                    "API Key",
                    true,
                    true,
                    Some("re_…"),
                    Some("Resend → API Keys"),
                ),
                field(
                    "url",
                    "URL MCP (optionnel)",
                    false,
                    false,
                    Some("http://127.0.0.1:4000/mcp"),
                    None,
                ),
            ],
            resource_kind: None,
            popular: false,
        setup_intro: None,
            setup_sections: None,
            tools_help: Some(
                "Serveur MCP self-hosted requis (pas d'endpoint hébergé officiel)."
                    .into(),
            ),
                    auth_mode: Some("self_hosted".into()),
        },
        CatalogPreset {
            id: "posthog".into(),
            name: "PostHog".into(),
            description: "Product analytics — MCP officiel PostHog (OAuth).".into(),
            category: "observability".into(),
            docs_url: Some("https://posthog.com/docs/model-context-protocol".into()),
            default_url: Some("https://mcp.posthog.com/mcp".into()),
            fields: vec![
                field(
                    "api_key",
                    "Personal API Key (optionnel)",
                    true,
                    false,
                    Some("phx_…"),
                    Some("Optionnel. Pour CI uniquement. PostHog → Settings → Personal API Keys (preset MCP Server). OAuth recommandé."),
                ),
                field(
                    "host",
                    "Host (optionnel)",
                    false,
                    false,
                    Some("https://eu.posthog.com"),
                    Some("Optionnel. OAuth détecte automatiquement US/EU selon ton compte."),
                ),
                field(
                    "url",
                    "URL MCP",
                    false,
                    false,
                    Some("https://mcp.posthog.com/mcp"),
                    Some("Endpoint hébergé PostHog"),
                ),
            ],
            resource_kind: None,
            popular: false,
            setup_intro: Some(
                "OAuth recommandé — connexion directe avec ton compte PostHog."
                    .into(),
            ),
            setup_sections: None,
            tools_help: Some(
                "OAuth supporté. Le MCP hébergé PostHog utilise OAuth avec découverte automatique de région (US/EU). API Key en fallback pour CI."
                    .into(),
            ),
                    auth_mode: Some("oauth".into()),
        },
        CatalogPreset {
            id: "discord".into(),
            name: "Discord".into(),
            description: "Bots et notifications Discord.".into(),
            category: "messaging".into(),
            docs_url: Some("https://discord.com/developers/docs".into()),
            default_url: None,
            fields: vec![
                field(
                    "bot_token",
                    "Bot Token",
                    true,
                    true,
                    Some("…"),
                    Some("Discord Developer Portal → Bot"),
                ),
                field(
                    "url",
                    "URL MCP (optionnel)",
                    false,
                    false,
                    Some("http://127.0.0.1:4200/mcp"),
                    None,
                ),
            ],
            resource_kind: None,
            popular: false,
        setup_intro: None,
            setup_sections: None,
            tools_help: Some(
                "Serveur MCP self-hosted requis. Bot Token dans le header Authorization."
                    .into(),
            ),
                    auth_mode: Some("self_hosted".into()),
        },
        CatalogPreset {
            id: "railway".into(),
            name: "Railway".into(),
            description: "Projets et services Railway.".into(),
            category: "infrastructure".into(),
            docs_url: Some("https://docs.railway.app".into()),
            default_url: None,
            fields: vec![
                field(
                    "api_token",
                    "API Token",
                    true,
                    true,
                    Some("…"),
                    Some("Railway → Account → Tokens"),
                ),
                field(
                    "url",
                    "URL MCP (optionnel)",
                    false,
                    false,
                    Some("http://127.0.0.1:4300/mcp"),
                    None,
                ),
            ],
            resource_kind: None,
            popular: false,
        setup_intro: None,
            setup_sections: None,
            tools_help: Some(
                "Serveur MCP self-hosted requis (pas d'endpoint hébergé officiel)."
                    .into(),
            ),
                    auth_mode: Some("self_hosted".into()),
        },
        CatalogPreset {
            id: "notion".into(),
            name: "Notion".into(),
            description: "Pages et bases — MCP officiel Notion (OAuth).".into(),
            category: "productivity".into(),
            docs_url: Some("https://developers.notion.com/docs/mcp".into()),
            default_url: Some("https://mcp.notion.com/mcp".into()),
            fields: vec![
                field(
                    "integration_token",
                    "Integration Token (optionnel)",
                    true,
                    false,
                    Some("ntn_…"),
                    Some("Le MCP hébergé utilise surtout OAuth."),
                ),
                field(
                    "url",
                    "URL MCP",
                    false,
                    false,
                    Some("https://mcp.notion.com/mcp"),
                    Some("Endpoint hébergé Notion"),
                ),
            ],
            resource_kind: None,
            popular: false,
            setup_intro: Some(
                "OAuth recommandé — connexion directe avec ton compte Notion."
                    .into(),
            ),
            setup_sections: None,
            tools_help: Some(
                "Le serveur Notion hébergé exige OAuth. Clique sur « Se connecter avec OAuth » ci-dessous pour autoriser l'accès aux tools MCP."
                    .into(),
            ),
                    auth_mode: Some("oauth".into()),
        },
        CatalogPreset {
            id: "stripe".into(),
            name: "Stripe".into(),
            description: "Paiements — MCP officiel Stripe (OAuth / secret key).".into(),
            category: "payments".into(),
            docs_url: Some("https://docs.stripe.com/mcp".into()),
            default_url: Some("https://mcp.stripe.com".into()),
            fields: vec![
                field(
                    "secret_key",
                    "Secret Key (optionnel)",
                    true,
                    false,
                    Some("sk_live_… / sk_test_…"),
                    Some("Voir docs.stripe.com/mcp — OAuth recommandé pour le MCP hébergé."),
                ),
                field(
                    "url",
                    "URL MCP",
                    false,
                    false,
                    Some("https://mcp.stripe.com"),
                    Some("Pas de suffixe /mcp"),
                ),
            ],
            resource_kind: None,
            popular: true,
            setup_intro: Some(
                "OAuth recommandé — connexion directe avec ton compte Stripe."
                    .into(),
            ),
            setup_sections: None,
            tools_help: Some(
                "Le serveur Stripe hébergé exige OAuth. Clique sur « Se connecter avec OAuth » ci-dessous pour autoriser l'accès aux tools MCP."
                    .into(),
            ),
                    auth_mode: Some("oauth".into()),
        },
        CatalogPreset {
            id: "github".into(),
            name: "GitHub MCP".into(),
            description: "Tools GitHub hébergés (Copilot MCP avec OAuth).".into(),
            category: "devops".into(),
            docs_url: Some("https://github.com/github/github-mcp-server".into()),
            default_url: Some("https://api.githubcopilot.com/mcp/".into()),
            fields: vec![
                field(
                    "token",
                    "Personal Access Token (optionnel)",
                    true,
                    false,
                    Some("ghp_… / github_pat_…"),
                    Some("Optionnel. Pour CI uniquement. GitHub → Settings → Developer settings → Personal access tokens. OAuth recommandé pour usage interactif."),
                ),
                field(
                    "url",
                    "URL MCP",
                    false,
                    false,
                    Some("https://api.githubcopilot.com/mcp/"),
                    Some("Hébergé GitHub Copilot (OAuth supporté)"),
                ),
            ],
            resource_kind: None,
            popular: false,
            setup_intro: Some(
                "OAuth recommandé — connexion directe avec ton compte GitHub."
                    .into(),
            ),
            setup_sections: None,
            tools_help: Some(
                "OAuth supporté. Le MCP Copilot hébergé utilise OAuth (clients compatibles). PAT en fallback pour CI ou GitHub Apps pré-enregistrées."
                    .into(),
            ),
                    auth_mode: Some("oauth".into()),
        },
        CatalogPreset {
            id: "x".into(),
            name: "X".into(),
            description: "Posts, utilisateurs, bookmarks et tendances — MCP officiel X (OAuth).".into(),
            category: "messaging".into(),
            docs_url: Some("https://docs.x.com/tools/mcp".into()),
            default_url: Some("https://api.x.com/mcp".into()),
            fields: vec![
                field(
                    "oauth_client_id",
                    "Client ID OAuth (app X)",
                    false,
                    false,
                    Some("xxxxxxxx"),
                    Some("X n'enregistre pas les clients dynamiquement. Crée une app OAuth 2.0 (Native / PKCE) dans la console développeur X, puis colle le Client ID."),
                ),
                field(
                    "oauth_client_secret",
                    "Client Secret (optionnel)",
                    true,
                    false,
                    Some("…"),
                    Some("Requis seulement pour une app confidentielle. Une Native App PKCE n'en a pas besoin."),
                ),
                field(
                    "api_token",
                    "Bearer App-only (optionnel, lecture)",
                    true,
                    false,
                    Some("AAAAAAAA…"),
                    Some("Jeton Bearer de l'app pour un accès lecture seule, sans connexion utilisateur."),
                ),
                field(
                    "url",
                    "URL MCP",
                    false,
                    false,
                    Some("https://api.x.com/mcp"),
                    Some("Endpoint hébergé officiel. Variante lecture : https://api.x.com/mcp?read_only=true"),
                ),
            ],
            resource_kind: None,
            popular: true,
            setup_intro: Some(
                "OAuth recommandé. X exige un Client ID d'application (pas de Dynamic Client Registration)."
                    .into(),
            ),
            setup_sections: Some(vec![
                section(
                    "1. Créer une app X",
                    "Ouvre la console développeur X → crée un projet et une app.\nActive OAuth 2.0. Type Native App pour PKCE, ou Web App si tu as un secret.",
                ),
                section(
                    "2. Redirect URI",
                    "Ajoute l'URL de callback DevForge :\nhttps://<ton-domaine>/api/v1/mcp/oauth/callback",
                ),
                section(
                    "3. Coller le Client ID",
                    "Copie le Client ID (et le secret si l'app est confidentielle) dans les champs ci-dessous, puis lance OAuth.",
                ),
            ]),
            tools_help: Some(
                "Le MCP X hébergé (https://api.x.com/mcp) utilise OAuth 2.1 avec PKCE. Renseigne le Client ID de ton app, puis clique « Se connecter avec OAuth »."
                    .into(),
            ),
            auth_mode: Some("oauth".into()),
        },
        CatalogPreset {
            id: "custom".into(),
            name: "MCP personnalisé".into(),
            description:
                "Serveur MCP en Streamable HTTP ou SSE (ZimaTools, Home Assistant, DevForge, freefall)."
                    .into(),
            category: "other".into(),
            docs_url: None,
            default_url: None,
            fields: vec![
                field("name", "Nom", false, true, Some("Maison"), None),
                field(
                    "url",
                    "URL",
                    false,
                    true,
                    Some("http://192.168.1.20:9000/mcp"),
                    Some("Streamable HTTP (/mcp) ou SSE (/sse). Une adresse du réseau local est acceptée."),
                ),
                field(
                    "auth_header",
                    "Authorization (optionnel)",
                    true,
                    false,
                    Some("Bearer …"),
                    Some("Laissé vide si le serveur n'exige pas de jeton, comme un Ollama ou un MCP local."),
                ),
                field(
                    "header:X-Api-Key",
                    "En-tête X-Api-Key (optionnel)",
                    true,
                    false,
                    Some("clé du serveur"),
                    Some("Deuxième en-tête, par exemple pour ZimaTools."),
                ),
                field(
                    "oauth_client_id",
                    "Client ID OAuth (optionnel)",
                    false,
                    false,
                    Some("si le fournisseur n'accepte ni CIMD ni DCR"),
                    Some("Laisse vide pour la détection automatique CIMD puis DCR."),
                ),
                field(
                    "oauth_client_secret",
                    "Client Secret OAuth (optionnel)",
                    true,
                    false,
                    Some("…"),
                    Some("Uniquement si l'application OAuth est confidentielle."),
                ),
            ],
            resource_kind: None,
            popular: false,
            setup_intro: Some(
                "Colle l'URL du serveur. Teste la connexion : DevForge liste les outils sans afficher les secrets."
                    .into(),
            ),
            setup_sections: None,
            tools_help: Some(
                "Le client parle Streamable HTTP, bascule tout seul vers le SSE historique, et accepte des en-têtes personnalisés.".into(),
            ),
            auth_mode: Some("self_hosted".into()),
        },
    ]
}

pub fn catalog_as_json() -> Value {
    json!({ "data": catalog() })
}

pub fn find_preset(id: &str) -> Option<CatalogPreset> {
    catalog().into_iter().find(|p| p.id == id)
}
