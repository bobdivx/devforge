//! Détection d'un serveur MCP distant : transport, auth, outils.

use crate::http_client::HttpMcpRemoteClient;
use crate::oauth::{discover_oauth_detailed, origin_of};
use crate::{McpRemoteClient, McpServerConfig};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProbeOauth {
    pub issuer: Option<String>,
    pub authorization_endpoint: Option<String>,
    pub token_endpoint: Option<String>,
    pub registration_endpoint: Option<String>,
    pub scopes: Vec<String>,
    pub cimd: bool,
    pub dcr: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProbeResult {
    pub ok: bool,
    pub url: String,
    pub transport: String,
    pub auth_mode: String,
    pub oauth: Option<ProbeOauth>,
    pub tools: Vec<String>,
    pub tool_count: usize,
    pub message: String,
}

/// Autorise LAN / localhost (NAS auto-hébergé) et bloque métadonnées cloud + schémas dangereux.
pub fn assert_probe_url(raw: &str) -> Result<reqwest::Url, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("URL requise.".into());
    }
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL invalide.".into());
    }
    let url = reqwest::Url::parse(raw).map_err(|_| "URL invalide.".to_string())?;
    match url.scheme() {
        "http" | "https" => {}
        _ => return Err("Seuls http et https sont acceptés.".into()),
    }
    if url.host_str().is_none() {
        return Err("Hôte manquant.".into());
    }
    if url.username() != "" || url.password().is_some() {
        return Err("Les identifiants dans l'URL ne sont pas acceptés.".into());
    }
    Ok(url)
}

pub fn ip_is_blocked_for_probe(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => ipv4_blocked(v4),
        IpAddr::V6(v6) => ipv6_blocked(v6),
    }
}

fn ipv4_blocked(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    v4.is_unspecified()
        || v4.is_broadcast()
        || v4.is_multicast()
        || v4.is_link_local()
        || o[0] == 0
        || (o[0] == 169 && o[1] == 254)
}

fn ipv6_blocked(v6: Ipv6Addr) -> bool {
    if let Some(v4) = v6.to_ipv4_mapped() {
        return ipv4_blocked(v4);
    }
    let s = v6.segments();
    v6.is_unspecified() || v6.is_multicast() || (s[0] & 0xffc0) == 0xfe80
}

pub async fn resolve_and_guard(url: &reqwest::Url) -> Result<(), String> {
    let host = url.host_str().ok_or_else(|| "Hôte manquant.".to_string())?;
    if let Ok(ip) = host.parse::<IpAddr>() {
        if ip_is_blocked_for_probe(ip) {
            return Err("Adresse refusée (métadonnées cloud ou lien local).".into());
        }
        return Ok(());
    }
    let port = url.port_or_known_default().unwrap_or(80);
    let lookup = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        tokio::net::lookup_host((host, port)),
    )
    .await
    .map_err(|_| "Résolution DNS trop lente.".to_string())?
    .map_err(|e| format!("DNS : {e}"))?;
    let addrs: Vec<_> = lookup.collect();
    if addrs.is_empty() {
        return Err("Hôte introuvable.".into());
    }
    if addrs.iter().any(|a| ip_is_blocked_for_probe(a.ip())) {
        return Err("Adresse refusée (métadonnées cloud ou lien local).".into());
    }
    Ok(())
}

/// Sonde un URL MCP : initialize / tools/list, sinon découverte OAuth.
pub async fn probe_remote(
    url: &str,
    headers: HashMap<String, String>,
    transport: Option<&str>,
) -> ProbeResult {
    let parsed = match assert_probe_url(url) {
        Ok(u) => u,
        Err(message) => {
            return ProbeResult {
                ok: false,
                url: url.to_string(),
                message,
                ..Default::default()
            };
        }
    };
    if let Err(message) = resolve_and_guard(&parsed).await {
        return ProbeResult {
            ok: false,
            url: parsed.to_string(),
            message,
            ..Default::default()
        };
    }

    let transport = transport.unwrap_or("auto").to_string();
    let server = McpServerConfig {
        id: "probe".into(),
        name: "probe".into(),
        url: parsed.to_string(),
        enabled: true,
        headers: headers.clone(),
        transport: transport.clone(),
        ..Default::default()
    };
    let client = HttpMcpRemoteClient::new();
    match tokio::time::timeout(
        std::time::Duration::from_secs(18),
        client.list_tools(&server),
    )
    .await
    {
        Ok(Ok(tools)) => {
            let names: Vec<String> = tools.iter().map(|t| t.name.clone()).take(40).collect();
            let detected = if crate::sse::looks_like_sse_url(server.url.as_str()) {
                "sse"
            } else if transport == "sse" {
                "sse"
            } else {
                "streamable_http"
            };
            ProbeResult {
                ok: true,
                url: server.url.clone(),
                transport: detected.into(),
                auth_mode: if headers.is_empty() {
                    "none".into()
                } else {
                    "bearer_or_headers".into()
                },
                tools: names.clone(),
                tool_count: tools.len(),
                message: if tools.is_empty() {
                    "Connexion établie, aucun outil listé.".into()
                } else {
                    format!("{} outil(s) détecté(s).", tools.len())
                },
                oauth: None,
            }
        }
        Ok(Err(e)) => {
            let msg = e.to_string();
            let unauthorized = crate::http_client::error_is_unauthorized(&e)
                || msg.contains("HTTP 401")
                || msg.contains("HTTP 403");
            if unauthorized {
                return probe_oauth(&server, &msg).await;
            }
            // Dernier essai : peut-être OAuth même sans 401 propre.
            let oauth = probe_oauth(&server, &msg).await;
            if oauth.auth_mode == "oauth" {
                oauth
            } else {
                ProbeResult {
                    ok: false,
                    url: server.url,
                    transport: transport,
                    auth_mode: if headers.is_empty() {
                        "none".into()
                    } else {
                        "bearer_or_headers".into()
                    },
                    message: redact_probe_error(&msg),
                    ..Default::default()
                }
            }
        }
        Err(_) => ProbeResult {
            ok: false,
            url: server.url,
            transport,
            message: "Délai dépassé pendant la détection.".into(),
            ..Default::default()
        },
    }
}

async fn probe_oauth(server: &McpServerConfig, fallback: &str) -> ProbeResult {
    let base = origin_of(&server.url).unwrap_or_else(|| server.url.clone());
    match discover_oauth_detailed(&base, &server.url).await {
        Ok((doc, prm)) => {
            let mut scopes = doc.scopes_supported.clone().unwrap_or_default();
            if scopes.is_empty() {
                if let Some(p) = prm.as_ref() {
                    scopes = p.scopes_supported.clone().unwrap_or_default();
                }
            }
            let dcr = doc
                .registration_endpoint
                .as_deref()
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            ProbeResult {
                ok: true,
                url: server.url.clone(),
                transport: if crate::sse::looks_like_sse_url(&server.url) {
                    "sse".into()
                } else {
                    "streamable_http".into()
                },
                auth_mode: "oauth".into(),
                oauth: Some(ProbeOauth {
                    issuer: doc.issuer.clone(),
                    authorization_endpoint: doc.authorization_endpoint.clone(),
                    token_endpoint: doc.token_endpoint.clone(),
                    registration_endpoint: doc.registration_endpoint.clone(),
                    scopes,
                    cimd: doc.client_id_metadata_document_supported,
                    dcr,
                }),
                message: "OAuth détecté. Connecte le compte pour lister les outils.".into(),
                ..Default::default()
            }
        }
        Err(_) => ProbeResult {
            ok: false,
            url: server.url.clone(),
            transport: "streamable_http".into(),
            auth_mode: "bearer_or_headers".into(),
            message: format!(
                "Authentification requise. {}",
                redact_probe_error(fallback)
            ),
            ..Default::default()
        },
    }
}

fn redact_probe_error(msg: &str) -> String {
    let cleaned = strip_html(msg);
    let clipped: String = cleaned.chars().take(180).collect();
    let redacted = devforge_shared::redact::redact_str(&clipped);
    if redacted.to_ascii_lowercase().contains("<!doctype")
        || redacted.to_ascii_lowercase().contains("<html")
    {
        if let Some(status) = http_status_of(&redacted) {
            return format!("Le serveur a répondu HTTP {status}, sans réponse MCP.");
        }
        return "Le serveur n'a pas renvoyé de réponse MCP.".into();
    }
    if redacted.trim().is_empty() {
        "Le serveur n'a pas renvoyé de réponse MCP.".into()
    } else if let Some(status) = http_status_of(&redacted) {
        if status == 401 || status == 403 {
            format!("Authentification requise (HTTP {status}).")
        } else {
            format!("Aucun serveur MCP à cette URL (HTTP {status}).")
        }
    } else {
        redacted
    }
}

fn strip_html(msg: &str) -> String {
    let lower = msg.to_ascii_lowercase();
    if let Some(idx) = lower.find("<!doctype").or_else(|| lower.find("<html")) {
        let head = msg[..idx].trim().trim_end_matches(':').trim();
        if head.is_empty() {
            return "réponse HTML".into();
        }
        return head.to_string();
    }
    msg.to_string()
}

fn http_status_of(msg: &str) -> Option<u16> {
    let marker = "HTTP ";
    let idx = msg.find(marker)?;
    let digits: String = msg[idx + marker.len()..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn allows_lan_and_localhost_but_blocks_metadata() {
        assert!(assert_probe_url("http://192.168.1.20:9000/mcp").is_ok());
        assert!(assert_probe_url("http://127.0.0.1:3000/mcp").is_ok());
        assert!(assert_probe_url("file:///etc/passwd").is_err());
        assert!(ip_is_blocked_for_probe("169.254.169.254".parse().unwrap()));
        assert!(!ip_is_blocked_for_probe("192.168.1.20".parse().unwrap()));
        assert!(!ip_is_blocked_for_probe("127.0.0.1".parse().unwrap()));
    }

    #[test]
    fn probe_error_hides_html_bodies() {
        let raw = "MCP probe SSE → HTTP 404 Not Found: <!doctype html><html><title>Example Domain</title>";
        let cleaned = redact_probe_error(raw);
        assert!(!cleaned.to_ascii_lowercase().contains("<html"));
        assert!(!cleaned.to_ascii_lowercase().contains("doctype"));
        assert!(cleaned.contains("HTTP 404"), "{cleaned}");
        assert!(!cleaned.contains("probe"), "{cleaned}");
    }

    #[tokio::test]
    async fn detects_open_streamable_server() {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/mcp"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": { "tools": [{ "name": "hello", "description": "hi" }] }
            })))
            .mount(&mock)
            .await;
        // initialize + initialized + tools/list all hit POST /mcp; returning tools
        // for every call still lets parse succeed on the last tools/list because
        // initialize result without tools yields empty then... wait, rpc uses
        // initialize result only for handshake and tools/list separately.
        // Our mock returns tools for every POST including initialize. That's OK:
        // initialize result is ignored; tools/list parse reads tools.
        let result = probe_remote(&format!("{}/mcp", mock.uri()), HashMap::new(), Some("streamable_http")).await;
        assert!(result.ok, "{}", result.message);
        assert_eq!(result.auth_mode, "none");
        assert!(result.tools.iter().any(|t| t == "hello"));
    }

    #[tokio::test]
    async fn detects_oauth_on_401() {
        let mock = MockServer::start().await;
        let issuer = mock.uri();
        Mock::given(method("POST"))
            .and(path("/mcp"))
            .respond_with(ResponseTemplate::new(401).insert_header(
                "WWW-Authenticate",
                format!(
                    "Bearer resource_metadata=\"{issuer}/.well-known/oauth-protected-resource/mcp\""
                )
                .as_str(),
            ))
            .mount(&mock)
            .await;
        Mock::given(method("GET"))
            .and(path("/.well-known/oauth-protected-resource/mcp"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "resource": format!("{issuer}/mcp"),
                "authorization_servers": [issuer]
            })))
            .mount(&mock)
            .await;
        Mock::given(method("GET"))
            .and(path("/.well-known/oauth-authorization-server"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "issuer": issuer,
                "authorization_endpoint": format!("{issuer}/authorize"),
                "token_endpoint": format!("{issuer}/token"),
                "registration_endpoint": format!("{issuer}/register"),
                "scopes_supported": ["read"]
            })))
            .mount(&mock)
            .await;
        let result = probe_remote(&format!("{issuer}/mcp"), HashMap::new(), None).await;
        assert_eq!(result.auth_mode, "oauth");
        let oauth = result.oauth.expect("oauth");
        assert!(oauth.dcr);
        assert_eq!(oauth.scopes, vec!["read".to_string()]);
    }
}
