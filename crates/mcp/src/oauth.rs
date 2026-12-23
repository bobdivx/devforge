//! OAuth 2.1 + PKCE pour serveurs MCP distants.
//!
//! Découverte : RFC 9728 (Protected Resource Metadata) + RFC 8414
//! (`oauth-authorization-server`) avec repli OIDC (`openid-configuration`).
//! Enregistrement client : CIMD, DCR (RFC 7591), ou identifiants manuels.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use devforge_shared::{DevForgeError, Result};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Document de découverte OAuth 2.0 (RFC 8414 / RFC 9728 MCP)
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OAuthDiscoveryDocument {
    pub issuer: Option<String>,
    pub authorization_endpoint: Option<String>,
    pub token_endpoint: Option<String>,
    pub revocation_endpoint: Option<String>,
    pub registration_endpoint: Option<String>,
    pub scopes_supported: Option<Vec<String>>,
    pub response_types_supported: Option<Vec<String>>,
    pub grant_types_supported: Option<Vec<String>>,
    pub code_challenge_methods_supported: Option<Vec<String>>,
    #[serde(default)]
    pub client_id_metadata_document_supported: bool,
    pub token_endpoint_auth_methods_supported: Option<Vec<String>>,
}

/// OAuth Protected Resource Metadata (RFC 9728 MCP)
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProtectedResourceMetadata {
    pub resource: Option<String>,
    pub authorization_servers: Option<Vec<String>>,
    pub scopes_supported: Option<Vec<String>>,
}

/// Réponse OAuth token exchange
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub expires_in: Option<i64>,
    #[serde(default)]
    pub token_type: String,
    #[serde(default)]
    pub scope: String,
}

/// Client OAuth enregistré (DCR) ou fourni manuellement.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RegisteredClient {
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    #[serde(default)]
    pub token_endpoint_auth_method: String,
}

/// Mode d'enregistrement client retenu pour un serveur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientRegistrationMode {
    Cimd,
    Dcr,
    Manual,
}

impl ClientRegistrationMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cimd => "cimd",
            Self::Dcr => "dcr",
            Self::Manual => "manual",
        }
    }
}

/// Choisit CIMD, puis DCR, puis les identifiants manuels.
pub fn pick_registration_mode(
    doc: &OAuthDiscoveryDocument,
    manual_client_id: &str,
) -> ClientRegistrationMode {
    if doc.client_id_metadata_document_supported {
        ClientRegistrationMode::Cimd
    } else if doc
        .registration_endpoint
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
    {
        ClientRegistrationMode::Dcr
    } else if !manual_client_id.trim().is_empty() {
        ClientRegistrationMode::Manual
    } else {
        ClientRegistrationMode::Manual
    }
}

/// URL publique du Client ID Metadata Document DevForge.
pub fn cimd_client_id(public_base: &str) -> String {
    format!(
        "{}/.well-known/mcp-client.json",
        public_base.trim_end_matches('/')
    )
}

/// Document CIMD servi par DevForge.
pub fn cimd_document(public_base: &str, logo_uri: Option<&str>) -> serde_json::Value {
    let base = public_base.trim_end_matches('/');
    let client_id = cimd_client_id(base);
    let redirect_uri = format!("{base}/api/v1/mcp/oauth/callback");
    let mut doc = serde_json::json!({
        "client_id": client_id,
        "client_name": "DevForge",
        "redirect_uris": [redirect_uri],
        "token_endpoint_auth_method": "none",
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "client_uri": base,
    });
    if let Some(logo) = logo_uri.filter(|s| !s.is_empty()) {
        doc["logo_uri"] = serde_json::Value::String(logo.to_string());
    }
    doc
}

/// PKCE code verifier (43-128 chars unreserved)
pub fn generate_code_verifier() -> String {
    let mut rng = rand::thread_rng();
    let bytes: Vec<u8> = (0..32).map(|_| rng.gen()).collect();
    URL_SAFE_NO_PAD.encode(&bytes)
}

/// PKCE code challenge = BASE64URL(SHA256(verifier))
pub fn code_challenge(verifier: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    let hash = hasher.finalize();
    URL_SAFE_NO_PAD.encode(&hash)
}

/// State aléatoire anti-CSRF
pub fn generate_state() -> String {
    let mut rng = rand::thread_rng();
    let bytes: Vec<u8> = (0..24).map(|_| rng.gen()).collect();
    URL_SAFE_NO_PAD.encode(&bytes)
}

fn oauth_http() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::limited(4))
        .build()
        .map_err(|e| DevForgeError::Message(format!("Reqwest build: {e}")))
}

/// Origine `scheme://host[:port]` d'une URL.
pub fn origin_of(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    let port = parsed
        .port()
        .map(|p| format!(":{p}"))
        .unwrap_or_default();
    Some(format!("{}://{}{}", parsed.scheme(), host, port))
}

fn path_of(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .map(|u| {
            let p = u.path().trim_end_matches('/');
            if p.is_empty() {
                String::new()
            } else {
                p.to_string()
            }
        })
        .unwrap_or_default()
}

/// Candidats RFC 9728 pour un MCP `https://host/path`.
pub fn protected_resource_candidates(mcp_url: &str) -> Vec<String> {
    let Some(origin) = origin_of(mcp_url) else {
        return Vec::new();
    };
    let path = path_of(mcp_url);
    let mut out = Vec::new();
    if !path.is_empty() {
        out.push(format!(
            "{origin}/.well-known/oauth-protected-resource{path}"
        ));
    }
    out.push(format!("{origin}/.well-known/oauth-protected-resource"));
    out
}

/// Candidats RFC 8414 + OIDC pour un issuer.
pub fn authorization_server_candidates(issuer: &str) -> Vec<String> {
    let issuer = issuer.trim().trim_end_matches('/');
    if issuer.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if issuer.contains("/.well-known/") {
        out.push(issuer.to_string());
        return out;
    }
    let origin = origin_of(issuer).unwrap_or_else(|| issuer.to_string());
    let path = path_of(issuer);
    if !path.is_empty() {
        out.push(format!(
            "{origin}/.well-known/oauth-authorization-server{path}"
        ));
        out.push(format!("{origin}/.well-known/openid-configuration{path}"));
        out.push(format!("{issuer}/.well-known/openid-configuration"));
    }
    out.push(format!("{issuer}/.well-known/oauth-authorization-server"));
    out.push(format!(
        "{origin}/.well-known/oauth-authorization-server"
    ));
    out.push(format!("{issuer}/.well-known/openid-configuration"));
    out.push(format!("{origin}/.well-known/openid-configuration"));
    out.dedup();
    out
}

/// Découverte OAuth depuis un endpoint MCP distant (RFC 9728 + RFC 8414 + OIDC).
pub async fn discover_oauth(base_url: &str, mcp_url: &str) -> Result<OAuthDiscoveryDocument> {
    discover_oauth_detailed(base_url, mcp_url)
        .await
        .map(|(doc, _)| doc)
}

/// Découverte + métadonnées de ressource (scopes).
pub async fn discover_oauth_detailed(
    base_url: &str,
    mcp_url: &str,
) -> Result<(OAuthDiscoveryDocument, Option<ProtectedResourceMetadata>)> {
    let client = oauth_http()?;
    let mut prm: Option<ProtectedResourceMetadata> = None;

    // 1. Challenge WWW-Authenticate sur un POST MCP sans jeton.
    if !mcp_url.is_empty() {
        if let Ok(res) = client
            .post(mcp_url)
            .header("Accept", "application/json, text/event-stream")
            .header("Content-Type", "application/json")
            .header("MCP-Protocol-Version", "2025-03-26")
            .json(&serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "devforge", "version": "0" }
                }
            }))
            .send()
            .await
        {
            if res.status() == reqwest::StatusCode::UNAUTHORIZED {
                if let Some(www_auth) = res.headers().get("www-authenticate") {
                    if let Ok(hdr) = www_auth.to_str() {
                        if let Some(resource_meta_url) = extract_resource_metadata(hdr) {
                            if let Ok(found) =
                                fetch_protected_resource_metadata(&client, &resource_meta_url).await
                            {
                                prm = Some(found);
                            }
                        }
                        if prm.is_none() {
                            if let Some(url) = extract_as_uri(hdr) {
                                if let Ok(doc) = fetch_as_metadata(&client, &url).await {
                                    return Ok((doc, prm));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. RFC 9728 well-known (chemin puis racine).
    if prm.is_none() && !mcp_url.is_empty() {
        for candidate in protected_resource_candidates(mcp_url) {
            if let Ok(found) = fetch_protected_resource_metadata(&client, &candidate).await {
                prm = Some(found);
                break;
            }
        }
    }

    if let Some(ref meta) = prm {
        if let Some(servers) = meta.authorization_servers.as_ref() {
            if let Some(as_url) = servers.first() {
                if let Ok(doc) = fetch_as_from_issuer(&client, as_url).await {
                    return Ok((doc, prm));
                }
            }
        }
    }

    // 3. Repli : well-known sur l'origine MCP / base_url.
    let fallbacks = {
        let mut v = Vec::new();
        if !mcp_url.is_empty() {
            v.extend(authorization_server_candidates(
                &origin_of(mcp_url).unwrap_or_else(|| mcp_url.to_string()),
            ));
        }
        if !base_url.is_empty() {
            v.extend(authorization_server_candidates(base_url));
        }
        v
    };
    for url in fallbacks {
        if let Ok(doc) = fetch_as_metadata(&client, &url).await {
            if doc.authorization_endpoint.is_some() && doc.token_endpoint.is_some() {
                return Ok((doc, prm));
            }
        }
    }

    Err(DevForgeError::Message(
        "Découverte OAuth impossible (RFC 9728 / RFC 8414 / OIDC)".into(),
    ))
}

async fn fetch_as_from_issuer(
    client: &reqwest::Client,
    issuer: &str,
) -> Result<OAuthDiscoveryDocument> {
    for url in authorization_server_candidates(issuer) {
        if let Ok(doc) = fetch_as_metadata(client, &url).await {
            if doc.authorization_endpoint.is_some() || doc.token_endpoint.is_some() {
                return Ok(doc);
            }
        }
    }
    Err(DevForgeError::Message(format!(
        "Métadonnées AS introuvables pour {issuer}"
    )))
}

pub fn extract_resource_metadata(www_authenticate: &str) -> Option<String> {
    let trimmed = www_authenticate.trim();
    if let Some(start_idx) = trimmed.find("resource_metadata=") {
        let after_key = &trimmed[start_idx + "resource_metadata=".len()..];
        let value = after_key.trim_start_matches('"');
        let end_idx = value
            .find('"')
            .or_else(|| value.find(' '))
            .or_else(|| value.find(','))
            .unwrap_or(value.len());
        let url = &value[..end_idx];
        if !url.is_empty() {
            return Some(url.to_string());
        }
    }
    None
}

pub fn extract_as_uri(www_authenticate: &str) -> Option<String> {
    for part in www_authenticate.split(',') {
        let part = part.trim();
        if let Some(val) = part.strip_prefix("as_uri=") {
            let url = val.trim_matches('"').trim();
            if !url.is_empty() {
                return Some(url.to_string());
            }
        }
    }
    None
}

async fn fetch_protected_resource_metadata(
    client: &reqwest::Client,
    url: &str,
) -> Result<ProtectedResourceMetadata> {
    let res = client.get(url).send().await.map_err(|e| {
        DevForgeError::Message(format!("Protected Resource Metadata GET {url}: {e}"))
    })?;

    if !res.status().is_success() {
        return Err(DevForgeError::Message(format!(
            "Protected Resource Metadata {} → HTTP {}",
            url,
            res.status()
        )));
    }

    res.json()
        .await
        .map_err(|e| DevForgeError::Message(format!("Protected Resource Metadata parse: {e}")))
}

async fn fetch_as_metadata(client: &reqwest::Client, url: &str) -> Result<OAuthDiscoveryDocument> {
    let res = client
        .get(url)
        .send()
        .await
        .map_err(|e| DevForgeError::Message(format!("OAuth discovery GET {url}: {e}")))?;

    if !res.status().is_success() {
        return Err(DevForgeError::Message(format!(
            "OAuth discovery {} → HTTP {}",
            url,
            res.status()
        )));
    }

    res.json()
        .await
        .map_err(|e| DevForgeError::Message(format!("OAuth discovery parse: {e}")))
}

/// Enregistrement dynamique RFC 7591.
pub async fn register_client_dcr(
    registration_endpoint: &str,
    redirect_uri: &str,
    client_name: &str,
) -> Result<RegisteredClient> {
    let client = oauth_http()?;
    let body = serde_json::json!({
        "client_name": client_name,
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
        "application_type": "web",
    });
    let res = client
        .post(registration_endpoint)
        .header("Accept", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| DevForgeError::Message(format!("DCR POST: {e}")))?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(DevForgeError::Message(format!(
            "DCR → HTTP {status}: {}",
            text.chars().take(300).collect::<String>()
        )));
    }
    let parsed: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| DevForgeError::Message(format!("DCR parse: {e}")))?;
    let client_id = parsed
        .get("client_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if client_id.is_empty() {
        return Err(DevForgeError::Message(
            "DCR : client_id manquant dans la réponse".into(),
        ));
    }
    Ok(RegisteredClient {
        client_id,
        client_secret: parsed
            .get("client_secret")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        token_endpoint_auth_method: parsed
            .get("token_endpoint_auth_method")
            .and_then(|v| v.as_str())
            .unwrap_or("none")
            .to_string(),
    })
}

/// Construit l'URL d'autorisation OAuth + PKCE
pub fn build_authorization_url(
    doc: &OAuthDiscoveryDocument,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
    scopes: &[&str],
) -> Result<String> {
    build_authorization_url_with_resource(doc, client_id, redirect_uri, state, code_challenge, scopes, None)
}

pub fn build_authorization_url_with_resource(
    doc: &OAuthDiscoveryDocument,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
    scopes: &[&str],
    resource: Option<&str>,
) -> Result<String> {
    let auth_url = doc
        .authorization_endpoint
        .as_deref()
        .ok_or_else(|| DevForgeError::Message("authorization_endpoint manquant".into()))?;

    let mut params = vec![
        ("response_type", "code".to_string()),
        ("client_id", client_id.to_string()),
        ("redirect_uri", redirect_uri.to_string()),
        ("state", state.to_string()),
        ("code_challenge", code_challenge.to_string()),
        ("code_challenge_method", "S256".to_string()),
    ];

    let scope_str = scopes.join(" ");
    if !scope_str.is_empty() {
        params.push(("scope", scope_str));
    }
    if let Some(r) = resource.filter(|s| !s.is_empty()) {
        params.push(("resource", r.to_string()));
    }

    let query = params
        .into_iter()
        .map(|(k, v)| format!("{}={}", k, urlencoding::encode(&v)))
        .collect::<Vec<_>>()
        .join("&");

    let sep = if auth_url.contains('?') { '&' } else { '?' };
    Ok(format!("{}{}{}", auth_url, sep, query))
}

fn token_http() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| DevForgeError::Message(format!("Reqwest build: {e}")))
}

async fn post_token(
    token_endpoint: &str,
    params: &[(&str, &str)],
    client_secret: Option<&str>,
) -> Result<TokenResponse> {
    let client = token_http()?;
    let mut req = client.post(token_endpoint);
    if let Some(secret) = client_secret.filter(|s| !s.is_empty()) {
        // Certains AS (X) exigent client_secret_basic.
        let client_id = params
            .iter()
            .find(|(k, _)| *k == "client_id")
            .map(|(_, v)| *v)
            .unwrap_or("");
        req = req.basic_auth(client_id, Some(secret));
    }
    let res = req
        .form(params)
        .send()
        .await
        .map_err(|e| DevForgeError::Message(format!("Token POST: {e}")))?;

    let status = res.status();
    let text = res.text().await.unwrap_or_default();

    if !status.is_success() {
        // Repli client_secret_post si Basic a été refusé.
        if client_secret.filter(|s| !s.is_empty()).is_some()
            && (status.as_u16() == 401 || text.contains("invalid_client"))
        {
            return post_token_secret_post(token_endpoint, params, client_secret.unwrap()).await;
        }
        return Err(DevForgeError::Message(format!(
            "Token → HTTP {status}: {}",
            redact_token_error(&text)
        )));
    }

    parse_token_response(&text)
}

async fn post_token_secret_post(
    token_endpoint: &str,
    params: &[(&str, &str)],
    client_secret: &str,
) -> Result<TokenResponse> {
    let client = token_http()?;
    let mut owned: Vec<(String, String)> = params
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    owned.push(("client_secret".into(), client_secret.to_string()));
    let res = client
        .post(token_endpoint)
        .form(&owned)
        .send()
        .await
        .map_err(|e| DevForgeError::Message(format!("Token POST: {e}")))?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(DevForgeError::Message(format!(
            "Token → HTTP {status}: {}",
            redact_token_error(&text)
        )));
    }
    parse_token_response(&text)
}

fn parse_token_response(text: &str) -> Result<TokenResponse> {
    // Slack enveloppe parfois `{ "ok": true, "access_token": "..." }`
    // ou `{ "authed_user": { "access_token": ... } }`.
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
        if v.get("ok").and_then(|o| o.as_bool()) == Some(false) {
            let err = v
                .get("error")
                .and_then(|e| e.as_str())
                .unwrap_or("oauth_error");
            return Err(DevForgeError::Message(format!("Token refusé : {err}")));
        }
        if let Some(user) = v.get("authed_user") {
            if user.get("access_token").and_then(|t| t.as_str()).is_some()
                && v.get("access_token").is_none()
            {
                let mut token: TokenResponse = serde_json::from_value(user.clone())
                    .map_err(|e| DevForgeError::Message(format!("Token parse: {e}")))?;
                if token.scope.is_empty() {
                    token.scope = user
                        .get("scope")
                        .and_then(|s| s.as_str())
                        .unwrap_or("")
                        .to_string();
                }
                return Ok(token);
            }
        }
    }
    serde_json::from_str(text).map_err(|e| DevForgeError::Message(format!("Token parse: {e}")))
}

fn redact_token_error(text: &str) -> String {
    devforge_shared::redact::redact_str(&text.chars().take(300).collect::<String>())
}

/// Échange code → access_token (RFC 6749 + PKCE RFC 7636)
pub async fn exchange_code(
    token_endpoint: &str,
    client_id: &str,
    redirect_uri: &str,
    code: &str,
    code_verifier: &str,
) -> Result<TokenResponse> {
    exchange_code_with_secret(
        token_endpoint,
        client_id,
        None,
        redirect_uri,
        code,
        code_verifier,
    )
    .await
}

pub async fn exchange_code_with_secret(
    token_endpoint: &str,
    client_id: &str,
    client_secret: Option<&str>,
    redirect_uri: &str,
    code: &str,
    code_verifier: &str,
) -> Result<TokenResponse> {
    let params = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("client_id", client_id),
        ("code_verifier", code_verifier),
    ];
    post_token(token_endpoint, &params, client_secret).await
}

/// Refresh token (RFC 6749 Section 6)
pub async fn refresh_access_token(
    token_endpoint: &str,
    client_id: &str,
    refresh_token: &str,
) -> Result<TokenResponse> {
    refresh_access_token_with_secret(token_endpoint, client_id, None, refresh_token).await
}

pub async fn refresh_access_token_with_secret(
    token_endpoint: &str,
    client_id: &str,
    client_secret: Option<&str>,
    refresh_token: &str,
) -> Result<TokenResponse> {
    let params = [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", client_id),
    ];
    post_token(token_endpoint, &params, client_secret).await
}

/// `true` si le jeton expire dans moins de 60 s (ou est déjà expiré).
pub fn token_needs_refresh(expires_at: &str) -> bool {
    if expires_at.trim().is_empty() {
        return false;
    }
    match chrono::DateTime::parse_from_rfc3339(expires_at) {
        Ok(expires) => expires.timestamp() <= chrono::Utc::now().timestamp() + 60,
        Err(_) => false,
    }
}

pub fn expires_at_from_expires_in(expires_in: Option<i64>) -> String {
    match expires_in {
        Some(exp) if exp > 0 => (chrono::Utc::now() + chrono::Duration::seconds(exp)).to_rfc3339(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn pkce_flow() {
        let verifier = generate_code_verifier();
        assert!(verifier.len() >= 32);
        let challenge = code_challenge(&verifier);
        assert!(challenge.len() >= 32);
        assert_ne!(verifier, challenge);
    }

    #[test]
    fn state_generation() {
        let s1 = generate_state();
        let s2 = generate_state();
        assert!(s1.len() >= 20);
        assert_ne!(s1, s2);
    }

    #[test]
    fn extract_resource_metadata_from_www_authenticate() {
        let header = r#"Bearer resource_metadata="https://mcp.turso.ai/.well-known/oauth-protected-resource/mcp""#;
        let uri = extract_resource_metadata(header);
        assert_eq!(
            uri,
            Some("https://mcp.turso.ai/.well-known/oauth-protected-resource/mcp".into())
        );
    }

    #[test]
    fn extract_as_uri_from_www_authenticate() {
        let header = r#"Bearer realm="mcp", as_uri="https://auth.example.com/.well-known/oauth-authorization-server""#;
        let uri = extract_as_uri(header);
        assert_eq!(
            uri,
            Some("https://auth.example.com/.well-known/oauth-authorization-server".into())
        );
    }

    #[test]
    fn build_auth_url() {
        let doc = OAuthDiscoveryDocument {
            issuer: Some("https://auth.example.com".into()),
            authorization_endpoint: Some("https://auth.example.com/authorize".into()),
            token_endpoint: Some("https://auth.example.com/token".into()),
            revocation_endpoint: None,
            registration_endpoint: None,
            scopes_supported: None,
            response_types_supported: None,
            grant_types_supported: None,
            code_challenge_methods_supported: None,
            client_id_metadata_document_supported: false,
            token_endpoint_auth_methods_supported: None,
        };
        let url = build_authorization_url(
            &doc,
            "devforge-client",
            "https://app.example.com/api/v1/mcp/oauth/callback",
            "state123",
            "challenge456",
            &["read", "write"],
        )
        .unwrap();
        assert!(url.contains("response_type=code"));
        assert!(url.contains("client_id=devforge-client"));
        assert!(url.contains("code_challenge=challenge456"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("scope=read%20write"));
    }

    #[test]
    fn cimd_document_uses_public_base_and_redirect() {
        let doc = cimd_document("https://forge.example", Some("https://forge.example/logo.png"));
        assert_eq!(
            doc["client_id"],
            "https://forge.example/.well-known/mcp-client.json"
        );
        assert_eq!(
            doc["redirect_uris"][0],
            "https://forge.example/api/v1/mcp/oauth/callback"
        );
        assert_eq!(doc["token_endpoint_auth_method"], "none");
        let encoded = doc.to_string();
        assert!(!encoded.contains("secret"));
    }

    #[test]
    fn registration_priority_cimd_then_dcr_then_manual() {
        let mut doc = OAuthDiscoveryDocument::default();
        doc.client_id_metadata_document_supported = true;
        doc.registration_endpoint = Some("https://auth.example/register".into());
        assert_eq!(
            pick_registration_mode(&doc, "manual-id"),
            ClientRegistrationMode::Cimd
        );
        doc.client_id_metadata_document_supported = false;
        assert_eq!(
            pick_registration_mode(&doc, "manual-id"),
            ClientRegistrationMode::Dcr
        );
        doc.registration_endpoint = None;
        assert_eq!(
            pick_registration_mode(&doc, "manual-id"),
            ClientRegistrationMode::Manual
        );
    }

    #[test]
    fn well_known_candidates_cover_rfc_paths() {
        let prm = protected_resource_candidates("https://mcp.example.com/mcp");
        assert!(prm.iter().any(|u| u.ends_with("/oauth-protected-resource/mcp")));
        assert!(prm.iter().any(|u| u.ends_with("/oauth-protected-resource")));
        let as_urls = authorization_server_candidates("https://auth.example.com");
        assert!(as_urls
            .iter()
            .any(|u| u.ends_with("/.well-known/oauth-authorization-server")));
        assert!(as_urls
            .iter()
            .any(|u| u.ends_with("/.well-known/openid-configuration")));
    }

    #[test]
    fn refresh_window_is_sixty_seconds() {
        let soon = (chrono::Utc::now() + chrono::Duration::seconds(30)).to_rfc3339();
        let later = (chrono::Utc::now() + chrono::Duration::seconds(600)).to_rfc3339();
        assert!(token_needs_refresh(&soon));
        assert!(!token_needs_refresh(&later));
        assert!(!token_needs_refresh(""));
    }

    #[tokio::test]
    async fn discovers_prm_then_rfc8414_and_oidc_fallback() {
        let server = MockServer::start().await;
        let issuer = server.uri();
        Mock::given(method("GET"))
            .and(path("/.well-known/oauth-protected-resource/mcp"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "resource": format!("{issuer}/mcp"),
                "authorization_servers": [issuer],
                "scopes_supported": ["mcp"]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/.well-known/oauth-authorization-server"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/.well-known/openid-configuration"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "issuer": issuer,
                "authorization_endpoint": format!("{issuer}/authorize"),
                "token_endpoint": format!("{issuer}/token"),
                "registration_endpoint": format!("{issuer}/register"),
                "client_id_metadata_document_supported": true
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/mcp"))
            .respond_with(ResponseTemplate::new(401).insert_header(
                "WWW-Authenticate",
                format!(
                    "Bearer resource_metadata=\"{issuer}/.well-known/oauth-protected-resource/mcp\""
                )
                .as_str(),
            ))
            .mount(&server)
            .await;

        let mcp = format!("{issuer}/mcp");
        let (doc, prm) = discover_oauth_detailed(&issuer, &mcp).await.unwrap();
        assert_eq!(
            doc.authorization_endpoint.as_deref(),
            Some(format!("{issuer}/authorize").as_str())
        );
        assert!(doc.client_id_metadata_document_supported);
        assert_eq!(
            prm.unwrap().scopes_supported.unwrap(),
            vec!["mcp".to_string()]
        );
    }

    #[tokio::test]
    async fn dcr_registers_public_client() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/register"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "client_id": "dcr-client-1",
                "client_secret": "dcr-secret-value-never-leak",
                "token_endpoint_auth_method": "none"
            })))
            .mount(&server)
            .await;
        let registered = register_client_dcr(
            &format!("{}/register", server.uri()),
            "https://forge.example/api/v1/mcp/oauth/callback",
            "DevForge",
        )
        .await
        .unwrap();
        assert_eq!(registered.client_id, "dcr-client-1");
        assert_eq!(registered.client_secret, "dcr-secret-value-never-leak");
    }

    #[tokio::test]
    async fn refresh_rotates_access_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "new-access",
                "refresh_token": "new-refresh",
                "expires_in": 3600,
                "token_type": "Bearer",
                "scope": "mcp"
            })))
            .mount(&server)
            .await;
        let token = refresh_access_token(&format!("{}/token", server.uri()), "cid", "old-refresh")
            .await
            .unwrap();
        assert_eq!(token.access_token, "new-access");
        assert_eq!(token.refresh_token, "new-refresh");
    }
}
