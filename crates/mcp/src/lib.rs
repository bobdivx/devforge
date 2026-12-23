mod catalog;
mod http_client;
pub mod mcp_json;
mod oauth;
pub mod probe;
#[cfg(test)]
mod smoke_test;
mod sse;
pub mod stdio;
mod stdio_client;
mod turso;

pub use catalog::{
    catalog, catalog_as_json, find_preset, CatalogField, CatalogPreset, SetupSection,
};
pub use http_client::{error_is_unauthorized, HttpMcpRemoteClient};
pub use mcp_json::{
    parse_mcp_json, parse_mcp_json_value, ImportedRemote, ImportedStdio, McpJsonImport,
    SkippedStdio,
};
pub use oauth::{
    build_authorization_url, build_authorization_url_with_resource, cimd_client_id, cimd_document,
    code_challenge, discover_oauth, discover_oauth_detailed, exchange_code,
    exchange_code_with_secret, expires_at_from_expires_in, generate_code_verifier, generate_state,
    origin_of as oauth_origin, pick_registration_mode, refresh_access_token,
    refresh_access_token_with_secret, register_client_dcr, token_needs_refresh,
    ClientRegistrationMode, OAuthDiscoveryDocument, ProtectedResourceMetadata, RegisteredClient,
    TokenResponse,
};
pub use probe::{assert_probe_url, probe_remote, ProbeOauth, ProbeResult};
pub use stdio::{is_stdio, validate_stdio_config, StdioIsolation};
pub use stdio_client::{CompositeMcpClient, StdioMcpManager, StdioRuntimeStatus};
pub use turso::{create_db_token, libsql_url, list_databases, TursoDatabase};

use async_trait::async_trait;
use devforge_shared::{DevForgeError, Result, ToolDefinition};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

fn default_transport() -> String {
    "auto".into()
}

/// A remote MCP server DevForge can call as a client.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    /// Preset catalogue (`turso`, `slack`, …) si applicable.
    #[serde(default)]
    pub catalog_id: Option<String>,
    /// Métadonnées non secrètes (ex. org Turso).
    #[serde(default)]
    pub meta: HashMap<String, String>,
    /// Secrets (api tokens) — ne jamais logger.
    #[serde(default)]
    pub secrets: HashMap<String, String>,
    #[serde(default)]
    pub workspace_uuid: String,
    /// OAuth 2.1 access token (si authentifié via OAuth plutôt qu'API key)
    #[serde(default)]
    pub oauth_access_token: String,
    /// OAuth refresh token
    #[serde(default)]
    pub oauth_refresh_token: String,
    /// Expiration ISO8601 du access token
    #[serde(default)]
    pub oauth_expires_at: String,
    /// Scopes OAuth accordés
    #[serde(default)]
    pub oauth_scopes: String,
    /// `auto` | `streamable_http` | `sse`
    #[serde(default = "default_transport")]
    pub transport: String,
    /// Client OAuth (CIMD URL, DCR ou saisie manuelle).
    #[serde(default)]
    pub oauth_client_id: String,
    /// Secret client OAuth — jamais exposé.
    #[serde(default)]
    pub oauth_client_secret: String,
    /// Token endpoint mémorisé pour le refresh.
    #[serde(default)]
    pub oauth_token_endpoint: String,
    /// `cimd` | `dcr` | `manual`
    #[serde(default)]
    pub oauth_registration: String,
    /// Binaire stdio (`npx`, `uvx`, `python3`, …).
    #[serde(default)]
    pub command: Option<String>,
    /// Arguments argv du processus stdio (jamais interpolés par un shell).
    #[serde(default)]
    pub args: Vec<String>,
    /// Variables d'environnement du processus stdio — traitées comme des secrets.
    #[serde(default)]
    pub env: HashMap<String, String>,
    /// Image Docker optionnelle pour isoler le serveur stdio.
    #[serde(default)]
    pub docker_image: Option<String>,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            url: String::new(),
            enabled: false,
            headers: HashMap::new(),
            catalog_id: None,
            meta: HashMap::new(),
            secrets: HashMap::new(),
            workspace_uuid: String::new(),
            oauth_access_token: String::new(),
            oauth_refresh_token: String::new(),
            oauth_expires_at: String::new(),
            oauth_scopes: String::new(),
            transport: default_transport(),
            oauth_client_id: String::new(),
            oauth_client_secret: String::new(),
            oauth_token_endpoint: String::new(),
            oauth_registration: String::new(),
            command: None,
            args: Vec::new(),
            env: HashMap::new(),
            docker_image: None,
        }
    }
}

impl McpServerConfig {
    /// Agent/API view: never returns secrets, header values, OAuth tokens or
    /// credentials embedded in the URL; only key names, masked placeholders
    /// (`ghp_…abcd` / `***`) and `has_value` flags.
    pub fn public_view(&self) -> Value {
        use devforge_shared::redact;
        let secrets_masked: HashMap<String, String> = self
            .secrets
            .iter()
            .map(|(k, v)| (k.clone(), redact::mask_secret(v)))
            .collect();
        let meta: serde_json::Map<String, Value> = self
            .meta
            .iter()
            .map(|(k, v)| {
                let shown = if redact::is_sensitive_key(k) {
                    redact::mask_secret(v)
                } else {
                    redact::redact_str(v)
                };
                (k.clone(), Value::String(shown))
            })
            .collect();
        let mut secret_keys: Vec<String> = self.secrets.keys().cloned().collect();
        secret_keys.sort();
        let mut header_keys: Vec<String> = self.headers.keys().cloned().collect();
        header_keys.sort();
        let mut env_keys: Vec<String> = self.env.keys().cloned().collect();
        env_keys.sort();
        let env_masked: HashMap<String, String> = self
            .env
            .iter()
            .map(|(k, v)| (k.clone(), redact::mask_secret(v)))
            .collect();

        json!({
            "id": self.id,
            "name": self.name,
            "url": redact::redact_url(&self.url),
            "enabled": self.enabled,
            "catalog_id": self.catalog_id,
            "meta": meta,
            "workspace_uuid": self.workspace_uuid,
            "has_secrets": !self.secrets.is_empty(),
            "secret_keys": secret_keys,
            "secrets": redact::masked_map(&self.secrets),
            "secrets_masked": secrets_masked,
            "header_keys": header_keys,
            "headers": redact::masked_map(&self.headers),
            "oauth_connected": !self.oauth_access_token.is_empty(),
            "oauth_access_token": { "has_value": !self.oauth_access_token.is_empty() },
            "oauth_refresh_token": { "has_value": !self.oauth_refresh_token.is_empty() },
            "oauth_expires_at": self.oauth_expires_at,
            "oauth_scopes": self.oauth_scopes,
            "transport": if self.transport.trim().is_empty() { "auto" } else { self.transport.as_str() },
            "oauth_client_id": self.oauth_client_id,
            "oauth_client_secret": { "has_value": !self.oauth_client_secret.is_empty() },
            "oauth_registration": self.oauth_registration,
            "oauth_token_endpoint": self.oauth_token_endpoint,
            "command": self.command,
            "args": self.args,
            "docker_image": self.docker_image,
            "env_keys": env_keys,
            "env": redact::masked_map(&self.env),
            "env_masked": env_masked,
            "has_env": !self.env.is_empty(),
        })
    }

    pub fn is_stdio(&self) -> bool {
        stdio::is_stdio(self)
    }

    pub fn api_token(&self) -> Option<&str> {
        self.secrets
            .get("api_token")
            .or_else(|| self.secrets.get("api_key"))
            .or_else(|| self.secrets.get("access_token"))
            .or_else(|| self.secrets.get("bot_token"))
            .or_else(|| self.secrets.get("token"))
            .or_else(|| self.secrets.get("auth_token"))
            .or_else(|| self.secrets.get("secret_key"))
            .or_else(|| self.secrets.get("integration_token"))
            .map(String::as_str)
    }

    /// Préférer OAuth access token si présent et non expiré
    pub fn best_auth_token(&self) -> Option<String> {
        if !self.oauth_access_token.is_empty() {
            if !self.oauth_expires_at.is_empty() {
                if let Ok(expires) = chrono::DateTime::parse_from_rfc3339(&self.oauth_expires_at) {
                    if expires.timestamp() > chrono::Utc::now().timestamp() + 60 {
                        return Some(self.oauth_access_token.clone());
                    }
                }
            } else {
                return Some(self.oauth_access_token.clone());
            }
        }
        self.api_token().map(str::to_string)
    }

    pub fn oauth_client_secret_opt(&self) -> Option<&str> {
        if !self.oauth_client_secret.is_empty() {
            Some(self.oauth_client_secret.as_str())
        } else {
            self.secrets
                .get("oauth_client_secret")
                .or_else(|| self.secrets.get("client_secret"))
                .map(String::as_str)
        }
    }

    pub fn resolved_oauth_client_id(&self) -> Option<String> {
        if !self.oauth_client_id.is_empty() {
            return Some(self.oauth_client_id.clone());
        }
        self.secrets
            .get("client_id")
            .or_else(|| self.meta.get("client_id"))
            .cloned()
            .filter(|s| !s.is_empty())
    }
}

/// Persistance des jetons rafraîchis (implémentée par le serveur).
#[async_trait]
pub trait McpConfigStore: Send + Sync {
    async fn persist_server(&self, server: &McpServerConfig);
}

/// Snapshot of tools exposed by a remote MCP.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteTool {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub parameters: Value,
}

/// Local MCP surface: DevForge tools advertised to external MCP clients.
#[derive(Clone, Default)]
pub struct McpServerFacade {
    tools: Arc<RwLock<Vec<ToolDefinition>>>,
}

impl McpServerFacade {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn set_tools(&self, tools: Vec<ToolDefinition>) {
        *self.tools.write().await = tools;
    }

    pub async fn list_tools(&self) -> Vec<ToolDefinition> {
        self.tools.read().await.clone()
    }

    /// JSON-RPC-ish `tools/list` payload for MCP clients.
    pub async fn tools_list_payload(&self) -> Value {
        let tools = self.list_tools().await;
        json!({
            "tools": tools.into_iter().map(|t| json!({
                "name": t.name,
                "description": t.description,
                "inputSchema": t.parameters
            })).collect::<Vec<_>>()
        })
    }
}

#[async_trait]
pub trait McpRemoteClient: Send + Sync {
    async fn list_tools(&self, server: &McpServerConfig) -> Result<Vec<RemoteTool>>;
    async fn call_tool(
        &self,
        server: &McpServerConfig,
        tool_name: &str,
        arguments: Value,
    ) -> Result<Value>;

    async fn on_config_changed(&self, _server: &McpServerConfig) {}
    async fn on_removed(&self, _id: &str) {}
    async fn shutdown(&self) {}
    async fn stdio_status(&self, _server: &McpServerConfig) -> Option<StdioRuntimeStatus> {
        None
    }
    async fn restart_stdio(&self, _server: &McpServerConfig) -> Result<StdioRuntimeStatus> {
        Err(DevForgeError::Message(
            "Redémarrage stdio indisponible pour ce client.".into(),
        ))
    }
}

/// Client MCP distant non configuré — refuse les appels simulés.
pub struct StubMcpRemoteClient;

#[async_trait]
impl McpRemoteClient for StubMcpRemoteClient {
    async fn list_tools(&self, _server: &McpServerConfig) -> Result<Vec<RemoteTool>> {
        Err(DevForgeError::Message(
            "Client MCP distant non configuré — pas de simulation".into(),
        ))
    }

    async fn call_tool(
        &self,
        _server: &McpServerConfig,
        _tool_name: &str,
        _arguments: Value,
    ) -> Result<Value> {
        Err(DevForgeError::Message(
            "Client MCP distant non configuré — pas de simulation".into(),
        ))
    }
}

#[derive(Clone)]
pub struct McpClientRegistry {
    servers: Arc<RwLock<HashMap<String, McpServerConfig>>>,
    client: Arc<dyn McpRemoteClient>,
    store: Arc<RwLock<Option<Arc<dyn McpConfigStore>>>>,
}

impl McpClientRegistry {
    pub fn new(client: Arc<dyn McpRemoteClient>) -> Self {
        Self {
            servers: Arc::new(RwLock::new(HashMap::new())),
            client,
            store: Arc::new(RwLock::new(None)),
        }
    }

    pub async fn set_store(&self, store: Arc<dyn McpConfigStore>) {
        *self.store.write().await = Some(store);
    }

    async fn persist(&self, server: &McpServerConfig) {
        if let Some(store) = self.store.read().await.clone() {
            store.persist_server(server).await;
        }
    }

    async fn refresh_oauth(&self, server: &mut McpServerConfig) -> Result<()> {
        if server.oauth_refresh_token.is_empty() {
            return Err(DevForgeError::Message(
                "Jeton OAuth expiré — reconnecte le serveur.".into(),
            ));
        }
        let mut token_endpoint = server.oauth_token_endpoint.clone();
        if token_endpoint.is_empty() {
            let base = oauth::origin_of(&server.url).unwrap_or_else(|| server.url.clone());
            let doc = discover_oauth(&base, &server.url).await?;
            token_endpoint = doc.token_endpoint.unwrap_or_default();
            server.oauth_token_endpoint = token_endpoint.clone();
        }
        if token_endpoint.is_empty() {
            return Err(DevForgeError::Message(
                "token_endpoint introuvable pour rafraîchir OAuth.".into(),
            ));
        }
        let client_id = server
            .resolved_oauth_client_id()
            .unwrap_or_else(|| "devforge".into());
        let secret = server.oauth_client_secret_opt().map(str::to_string);
        let token = refresh_access_token_with_secret(
            &token_endpoint,
            &client_id,
            secret.as_deref(),
            &server.oauth_refresh_token,
        )
        .await?;
        server.oauth_access_token = token.access_token;
        if !token.refresh_token.is_empty() {
            server.oauth_refresh_token = token.refresh_token;
        }
        server.oauth_expires_at = expires_at_from_expires_in(token.expires_in);
        if !token.scope.is_empty() {
            server.oauth_scopes = token.scope;
        }
        self.upsert(server.clone()).await;
        self.persist(server).await;
        Ok(())
    }

    async fn prepare_server(&self, server_id: &str) -> Result<McpServerConfig> {
        let mut server = self
            .get(server_id)
            .await
            .ok_or_else(|| DevForgeError::NotFound(format!("MCP server: {server_id}")))?;
        if !server.enabled {
            return Err(DevForgeError::Message(format!(
                "MCP server désactivé: {server_id}"
            )));
        }
        if !server.is_stdio()
            && !server.oauth_access_token.is_empty()
            && token_needs_refresh(&server.oauth_expires_at)
            && !server.oauth_refresh_token.is_empty()
        {
            self.refresh_oauth(&mut server).await?;
        }
        Ok(server)
    }

    pub async fn upsert(&self, mut config: McpServerConfig) -> McpServerConfig {
        if config.id.is_empty() {
            config.id = format!("mcp_{}", &Uuid::new_v4().to_string()[..8]);
        }
        self.servers
            .write()
            .await
            .insert(config.id.clone(), config.clone());
        self.client.on_config_changed(&config).await;
        config
    }

    pub async fn remove(&self, id: &str) -> bool {
        let removed = self.servers.write().await.remove(id).is_some();
        if removed {
            self.client.on_removed(id).await;
        }
        removed
    }

    pub async fn shutdown(&self) {
        self.client.shutdown().await;
    }

    pub async fn stdio_status(&self, server_id: &str) -> Result<StdioRuntimeStatus> {
        let server = self
            .get(server_id)
            .await
            .ok_or_else(|| DevForgeError::NotFound(format!("MCP server: {server_id}")))?;
        self.client
            .stdio_status(&server)
            .await
            .ok_or_else(|| DevForgeError::Message("Ce serveur n'utilise pas stdio.".into()))
    }

    pub async fn restart_stdio(&self, server_id: &str) -> Result<StdioRuntimeStatus> {
        let server = self
            .get(server_id)
            .await
            .ok_or_else(|| DevForgeError::NotFound(format!("MCP server: {server_id}")))?;
        if !server.enabled {
            return Err(DevForgeError::Message(format!(
                "MCP server désactivé: {server_id}"
            )));
        }
        self.client.restart_stdio(&server).await
    }

    pub async fn list(&self) -> Vec<McpServerConfig> {
        let mut v: Vec<_> = self.servers.read().await.values().cloned().collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }

    pub async fn list_for_workspace(&self, workspace_uuid: &str) -> Vec<McpServerConfig> {
        let mut v: Vec<_> = self
            .list()
            .await
            .into_iter()
            .filter(|s| s.workspace_uuid.is_empty() || s.workspace_uuid == workspace_uuid)
            .collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }

    pub async fn get(&self, id: &str) -> Option<McpServerConfig> {
        let key = id.trim();
        if key.is_empty() {
            return None;
        }
        {
            let map = self.servers.read().await;
            if let Some(s) = map.get(key) {
                return Some(s.clone());
            }
        }
        // Résolution souple : catalog_id ou nom (ex. « github », « GitHub MCP »)
        let needle = key.to_ascii_lowercase();
        self.list().await.into_iter().find(|s| {
            s.catalog_id
                .as_deref()
                .map(|c| c.eq_ignore_ascii_case(&needle))
                .unwrap_or(false)
                || s.name.eq_ignore_ascii_case(&needle)
                || s.name.to_ascii_lowercase().contains(&needle)
        })
    }

    pub async fn list_remote_tools(&self, server_id: &str) -> Result<Vec<RemoteTool>> {
        let mut server = self.prepare_server(server_id).await?;
        // Préférer OAuth access token si présent
        if !server.is_stdio() {
            if let Some(tok) = server.best_auth_token() {
                let bearer = if tok.starts_with("Bearer ") {
                    tok
                } else {
                    format!("Bearer {tok}")
                };
                server.headers.insert("Authorization".into(), bearer);
            }
        }
        match self.client.list_tools(&server).await {
            Ok(tools) => Ok(tools),
            Err(e)
                if !server.is_stdio()
                    && error_is_unauthorized(&e)
                    && !server.oauth_refresh_token.is_empty() =>
            {
                self.refresh_oauth(&mut server).await?;
                if let Some(tok) = server.best_auth_token() {
                    let bearer = if tok.starts_with("Bearer ") {
                        tok
                    } else {
                        format!("Bearer {tok}")
                    };
                    server.headers.insert("Authorization".into(), bearer);
                }
                self.client.list_tools(&server).await
            }
            Err(e) => Err(e),
        }
        .map_err(|e| {
            let msg = e.to_string();
            if server.catalog_id.as_deref() == Some("cloudflare")
                && (msg.contains("insufficient_scope") || msg.contains("403"))
            {
                DevForgeError::Message(format!(
                    "{msg}\n→ Jeton créé depuis Mon profil : ajoute Utilisateur → Détails de l'utilisateur → Lu, puis recrée/reconnecte le jeton.\n→ Ou restreins Ressources du compte à un seul compte (surtout pour cfat_)."
                ))
            } else if server.catalog_id.as_deref() == Some("turso")
                && (msg.contains("401") || msg.contains("could not parse jwt") || msg.contains("unauthorized"))
            {
                DevForgeError::Message(format!(
                    "{msg}\n→ Le serveur MCP Turso hébergé (mcp.turso.ai) exige une connexion OAuth, pas un Platform API Token.\n→ Le token Platform sert uniquement à lister et lier les bases de données (resources), pas à appeler les tools MCP.\n→ Pour utiliser les tools MCP Turso : utilise l'authentification OAuth (bouton « Se connecter avec OAuth » dans l'UI)."
                ))
            } else {
                e
            }
        })
    }

    pub async fn call_remote_tool(
        &self,
        server_id: &str,
        tool_name: &str,
        arguments: Value,
    ) -> Result<Value> {
        let mut server = self.prepare_server(server_id).await?;
        match self
            .client
            .call_tool(&server, tool_name, arguments.clone())
            .await
        {
            Ok(v) => Ok(v),
            Err(e)
                if !server.is_stdio()
                    && error_is_unauthorized(&e)
                    && !server.oauth_refresh_token.is_empty() =>
            {
                self.refresh_oauth(&mut server).await?;
                self.client.call_tool(&server, tool_name, arguments).await
            }
            Err(e) => Err(e),
        }
    }
}

/// Facade combining local MCP server + remote client registry.
#[derive(Clone)]
pub struct McpFacade {
    pub server: McpServerFacade,
    pub clients: McpClientRegistry,
}

impl McpFacade {
    pub fn stub() -> Self {
        Self {
            server: McpServerFacade::new(),
            clients: McpClientRegistry::new(Arc::new(StubMcpRemoteClient)),
        }
    }

    pub fn with_http_client() -> Self {
        Self::with_universal_client()
    }

    pub fn with_universal_client() -> Self {
        Self {
            server: McpServerFacade::new(),
            clients: McpClientRegistry::new(Arc::new(CompositeMcpClient::new())),
        }
    }

    pub async fn shutdown(&self) {
        self.clients.shutdown().await;
    }
}

#[cfg(test)]
mod public_view_tests {
    use super::*;

    #[test]
    fn public_view_never_contains_secrets() {
        let tok = "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        let mut cfg = McpServerConfig {
            id: "mcp_1".into(),
            name: "GitHub".into(),
            url: format!("https://mcp.example.com/sse?token={tok}"),
            enabled: true,
            headers: HashMap::new(),
            catalog_id: Some("github".into()),
            meta: HashMap::new(),
            secrets: HashMap::new(),
            workspace_uuid: "ws".into(),
            oauth_access_token: "oauth-access-abcdefghijklmnop".into(),
            oauth_refresh_token: "oauth-refresh-abcdefghijklmnop".into(),
            oauth_expires_at: "2026-10-19T00:00:00Z".into(),
            oauth_scopes: "repo".into(),
            oauth_client_id: "https://forge.example/.well-known/mcp-client.json".into(),
            oauth_client_secret: "oauth-client-secret-never-leak".into(),
            ..Default::default()
        };
        cfg.headers
            .insert("Authorization".into(), format!("Bearer {tok}"));
        cfg.headers
            .insert("X-Api-Key".into(), "custom-header-secret".into());
        cfg.secrets.insert("api_token".into(), tok.into());
        cfg.meta.insert("org".into(), "acme".into());
        cfg.meta
            .insert("client_secret".into(), "meta-secret-value".into());
        cfg.env
            .insert("API_TOKEN".into(), "stdio-env-secret-never-leak".into());
        let v = cfg.public_view();
        let s = v.to_string();
        for leaked in [
            tok,
            "custom-header-secret",
            "oauth-access-abcdefghijklmnop",
            "oauth-refresh-abcdefghijklmnop",
            "meta-secret-value",
            "oauth-client-secret-never-leak",
            "stdio-env-secret-never-leak",
        ] {
            assert!(!s.contains(leaked), "{leaked} leaked: {s}");
        }
        assert_eq!(v["oauth_client_secret"]["has_value"], true);
        assert_eq!(v["url"], "https://mcp.example.com/sse?token=***");
        assert_eq!(v["secrets"]["api_token"]["has_value"], true);
        assert_eq!(v["headers"]["X-Api-Key"]["has_value"], true);
        assert_eq!(v["secret_keys"][0], "api_token");
        assert_eq!(v["meta"]["org"], "acme");
        assert_eq!(v["oauth_connected"], true);
        assert_eq!(v["oauth_refresh_token"]["has_value"], true);
        assert_eq!(v["env"]["API_TOKEN"]["has_value"], true);
        assert_eq!(v["env_keys"][0], "API_TOKEN");
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    struct RecordingClient {
        calls: std::sync::Mutex<u32>,
    }

    #[async_trait]
    impl McpRemoteClient for RecordingClient {
        async fn list_tools(&self, server: &McpServerConfig) -> Result<Vec<RemoteTool>> {
            let mut n = self.calls.lock().unwrap();
            *n += 1;
            if server.oauth_access_token == "fresh-access" {
                return Ok(vec![RemoteTool {
                    name: "ok".into(),
                    description: String::new(),
                    parameters: json!({}),
                }]);
            }
            Err(DevForgeError::Message(
                "MCP Test → HTTP 401 Unauthorized: ".into(),
            ))
        }
        async fn call_tool(
            &self,
            server: &McpServerConfig,
            _tool_name: &str,
            _arguments: Value,
        ) -> Result<Value> {
            if server.oauth_access_token == "fresh-access" {
                Ok(json!({"ok": true}))
            } else {
                Err(DevForgeError::Message(
                    "MCP Test → HTTP 401 Unauthorized: ".into(),
                ))
            }
        }
    }

    #[tokio::test]
    async fn refreshes_expired_token_before_list_and_retries_on_401() {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "fresh-access",
                "refresh_token": "fresh-refresh",
                "expires_in": 3600,
                "token_type": "Bearer"
            })))
            .mount(&mock)
            .await;

        let registry = McpClientRegistry::new(Arc::new(RecordingClient {
            calls: std::sync::Mutex::new(0),
        }));
        registry
            .upsert(McpServerConfig {
                id: "s1".into(),
                name: "S".into(),
                url: format!("{}/mcp", mock.uri()),
                enabled: true,
                oauth_access_token: "stale-access".into(),
                oauth_refresh_token: "old-refresh".into(),
                oauth_expires_at: (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339(),
                oauth_token_endpoint: format!("{}/token", mock.uri()),
                oauth_client_id: "cid".into(),
                ..Default::default()
            })
            .await;
        let tools = registry.list_remote_tools("s1").await.unwrap();
        assert_eq!(tools[0].name, "ok");
        let stored = registry.get("s1").await.unwrap();
        assert_eq!(stored.oauth_access_token, "fresh-access");
        let view = stored.public_view().to_string();
        assert!(!view.contains("fresh-access"));
        assert!(!view.contains("fresh-refresh"));
    }
}
