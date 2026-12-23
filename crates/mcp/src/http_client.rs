use crate::sse::{looks_like_sse_url, sse_rpc};
use crate::{McpRemoteClient, McpServerConfig, RemoteTool};
use async_trait::async_trait;
use devforge_shared::{DevForgeError, Result};
use serde_json::{json, Value};

/// Client MCP HTTP (Streamable HTTP en primaire, SSE historique en repli).
pub struct HttpMcpRemoteClient {
    http: reqwest::Client,
}

impl HttpMcpRemoteClient {
    pub fn new() -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(45))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    pub(crate) fn apply_auth_headers(
        mut req: reqwest::RequestBuilder,
        server: &McpServerConfig,
        session_id: Option<&str>,
    ) -> reqwest::RequestBuilder {
        let auth_added = if let Some(oauth_token) = server.best_auth_token() {
            let bearer = if oauth_token.starts_with("Bearer ") {
                oauth_token
            } else {
                format!("Bearer {}", oauth_token)
            };
            req = req.header("Authorization", bearer);
            true
        } else {
            false
        };

        for (k, v) in &server.headers {
            let key = k.to_ascii_lowercase();
            if key == "accept" || key == "content-type" {
                continue;
            }
            if key == "authorization" && auth_added {
                continue;
            }
            req = req.header(k.as_str(), v.as_str());
        }
        if let Some(sid) = session_id {
            req = req.header("Mcp-Session-Id", sid);
        }
        req
    }

    fn apply_auth(
        req: reqwest::RequestBuilder,
        server: &McpServerConfig,
        session_id: Option<&str>,
    ) -> reqwest::RequestBuilder {
        let req = req
            .header("Accept", "application/json, text/event-stream")
            .header("Content-Type", "application/json")
            .header("MCP-Protocol-Version", "2025-03-26");
        Self::apply_auth_headers(req, server, session_id)
    }

    /// Extrait le dernier JSON-RPC `result`/`error` d’un flux SSE (`data: {...}`).
    pub(crate) fn parse_sse_jsonrpc(text: &str) -> Result<Value> {
        let mut last: Option<Value> = None;
        for line in text.lines() {
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(data) {
                if v.get("result").is_some() || v.get("error").is_some() {
                    last = Some(v);
                } else if last.is_none() {
                    last = Some(v);
                }
            }
        }
        last.ok_or_else(|| {
            DevForgeError::Message(format!(
                "Réponse SSE MCP sans JSON-RPC: {}",
                text.chars().take(200).collect::<String>()
            ))
        })
    }

    async fn post_rpc(
        &self,
        server: &McpServerConfig,
        method: &str,
        params: Value,
        session_id: Option<&str>,
        id: u64,
    ) -> Result<(Value, Option<String>)> {
        if server.url.trim().is_empty() {
            return Err(DevForgeError::Message(
                "URL MCP vide — configure l’endpoint du serveur".into(),
            ));
        }
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let body_bytes = serde_json::to_vec(&body)
            .map_err(|e| DevForgeError::Message(format!("Sérialisation JSON-RPC: {e}")))?;
        let req = Self::apply_auth(
            self.http.post(&server.url).body(body_bytes),
            server,
            session_id,
        );
        let res = req
            .send()
            .await
            .map_err(|e| DevForgeError::Message(format!("MCP HTTP {}: {e}", server.url)))?;

        let status = res.status();
        let new_session = res
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let content_type = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let text = res.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(DevForgeError::Message(format!(
                "MCP {} → HTTP {status}: {}",
                server.name,
                text.chars().take(280).collect::<String>()
            )));
        }

        let v = if content_type.contains("text/event-stream")
            || text.contains("\ndata:")
            || text.starts_with("data:")
            || text.contains("event:")
        {
            Self::parse_sse_jsonrpc(&text)?
        } else {
            serde_json::from_str(&text).map_err(|e| {
                DevForgeError::Message(format!(
                    "Réponse MCP invalide: {e} — {}",
                    text.chars().take(160).collect::<String>()
                ))
            })?
        };

        if let Some(err) = v.get("error") {
            return Err(DevForgeError::Message(format!("MCP error: {err}")));
        }
        Ok((v.get("result").cloned().unwrap_or(v), new_session))
    }

    async fn post_notification(
        &self,
        server: &McpServerConfig,
        method: &str,
        params: Value,
        session_id: Option<&str>,
    ) -> Result<()> {
        let body = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        let body_bytes = serde_json::to_vec(&body)
            .map_err(|e| DevForgeError::Message(format!("Sérialisation JSON-RPC: {e}")))?;
        let req = Self::apply_auth(
            self.http.post(&server.url).body(body_bytes),
            server,
            session_id,
        );
        let res = req
            .send()
            .await
            .map_err(|e| DevForgeError::Message(format!("MCP HTTP {}: {e}", server.url)))?;
        let status = res.status();
        if !(status.is_success() || status.as_u16() == 202) {
            let text = res.text().await.unwrap_or_default();
            return Err(DevForgeError::Message(format!(
                "MCP {} notification {method} → HTTP {status}: {}",
                server.name,
                text.chars().take(200).collect::<String>()
            )));
        }
        Ok(())
    }

    async fn streamable_rpc(
        &self,
        server: &McpServerConfig,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        let (init, session) = self
            .post_rpc(
                server,
                "initialize",
                json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": {
                        "name": "devforge",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }),
                None,
                1,
            )
            .await?;

        let session_id = session.as_deref();
        let _ = init;

        let _ = self
            .post_notification(server, "notifications/initialized", json!({}), session_id)
            .await;

        let (result, _) = self.post_rpc(server, method, params, session_id, 2).await?;
        Ok(result)
    }

    fn transport_of(server: &McpServerConfig) -> &str {
        let t = server.transport.trim();
        if t.is_empty() {
            "auto"
        } else {
            t
        }
    }

    fn should_fallback_sse(err: &DevForgeError) -> bool {
        let msg = err.to_string().to_ascii_lowercase();
        if msg.contains("http 401") || msg.contains("http 403") {
            return false;
        }
        msg.contains("http 404")
            || msg.contains("http 405")
            || msg.contains("http 406")
            || msg.contains("http 415")
            || msg.contains("réponse mcp invalide")
            || msg.contains("sse mcp")
            || msg.contains("method not allowed")
    }

    /// Handshake puis exécute la méthode, avec repli SSE si besoin.
    async fn rpc(&self, server: &McpServerConfig, method: &str, params: Value) -> Result<Value> {
        match Self::transport_of(server) {
            "sse" => sse_rpc(&self.http, server, method, params).await,
            "streamable_http" | "http" => self.streamable_rpc(server, method, params).await,
            _ => {
                if looks_like_sse_url(&server.url) {
                    match sse_rpc(&self.http, server, method, params.clone()).await {
                        Ok(v) => return Ok(v),
                        Err(sse_err) => {
                            return match self.streamable_rpc(server, method, params).await {
                                Ok(v) => Ok(v),
                                Err(_) => Err(sse_err),
                            };
                        }
                    }
                }
                match self.streamable_rpc(server, method, params.clone()).await {
                    Ok(v) => Ok(v),
                    Err(e) if Self::should_fallback_sse(&e) => {
                        sse_rpc(&self.http, server, method, params).await
                    }
                    Err(e) => Err(e),
                }
            }
        }
    }
}

impl Default for HttpMcpRemoteClient {
    fn default() -> Self {
        Self::new()
    }
}

pub fn error_is_unauthorized(err: &DevForgeError) -> bool {
    let msg = err.to_string().to_ascii_lowercase();
    msg.contains("http 401") || msg.contains("unauthorized")
}

pub fn parse_remote_tools(result: &Value) -> Vec<RemoteTool> {
    let tools = result
        .get("tools")
        .and_then(|t| t.as_array())
        .cloned()
        .unwrap_or_default();
    tools
        .into_iter()
        .filter_map(|t| {
            let name = t.get("name")?.as_str()?.to_string();
            Some(RemoteTool {
                name,
                description: t
                    .get("description")
                    .and_then(|d| d.as_str())
                    .unwrap_or("")
                    .to_string(),
                parameters: t
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or(json!({ "type": "object" })),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::McpServerConfig;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn server_for(url: String, transport: &str) -> McpServerConfig {
        McpServerConfig {
            id: "test".into(),
            name: "Test".into(),
            url,
            enabled: true,
            transport: transport.into(),
            ..Default::default()
        }
    }

    #[test]
    fn request_body_serialization_no_charset() {
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {}
        });
        let bytes = serde_json::to_vec(&body).expect("serialization failed");
        let reconstructed: Value = serde_json::from_slice(&bytes).expect("deserialization failed");
        assert_eq!(
            reconstructed.get("method").and_then(|m| m.as_str()),
            Some("initialize")
        );

        let client = HttpMcpRemoteClient::new();
        let server = server_for("http://localhost".into(), "auto");
        let req_builder = client.http.post(&server.url).body(bytes);
        let _req = HttpMcpRemoteClient::apply_auth(req_builder, &server, None);
    }

    #[tokio::test]
    async fn streamable_http_initialize_handshake_then_lists_tools() {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/mcp"))
            .and(body_partial_json(json!({"method": "initialize"})))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("mcp-session-id", "sess-1")
                    .set_body_json(json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": {
                            "protocolVersion": "2025-03-26",
                            "capabilities": {},
                            "serverInfo": { "name": "strict", "version": "1" }
                        }
                    })),
            )
            .mount(&mock)
            .await;
        Mock::given(method("POST"))
            .and(path("/mcp"))
            .and(header("mcp-session-id", "sess-1"))
            .and(body_partial_json(json!({"method": "notifications/initialized"})))
            .respond_with(ResponseTemplate::new(202))
            .mount(&mock)
            .await;
        Mock::given(method("POST"))
            .and(path("/mcp"))
            .and(header("mcp-session-id", "sess-1"))
            .and(body_partial_json(json!({"method": "tools/list"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "result": { "tools": [{ "name": "ping", "description": "pong" }] }
            })))
            .mount(&mock)
            .await;

        let client = HttpMcpRemoteClient::new();
        let tools = client
            .list_tools(&server_for(format!("{}/mcp", mock.uri()), "streamable_http"))
            .await
            .unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "ping");
    }

    #[tokio::test]
    async fn legacy_sse_transport_lists_tools() {
        let mock = MockServer::start().await;
        let endpoint = format!("{}/messages", mock.uri());
        let sse_body = format!(
            "event: endpoint\ndata: {endpoint}\n\n\
             event: message\ndata: {{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocolVersion\":\"2025-03-26\",\"capabilities\":{{}},\"serverInfo\":{{\"name\":\"sse\",\"version\":\"1\"}}}}}}\n\n\
             event: message\ndata: {{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"tools\":[{{\"name\":\"legacy_ping\",\"description\":\"ok\"}}]}}}}\n\n"
        );
        Mock::given(method("GET"))
            .and(path("/sse"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse_body),
            )
            .mount(&mock)
            .await;
        Mock::given(method("POST"))
            .and(path("/messages"))
            .respond_with(ResponseTemplate::new(202))
            .mount(&mock)
            .await;

        let client = HttpMcpRemoteClient::new();
        let tools = client
            .list_tools(&server_for(format!("{}/sse", mock.uri()), "sse"))
            .await
            .unwrap();
        assert_eq!(tools[0].name, "legacy_ping");
    }

    #[tokio::test]
    async fn auto_falls_back_to_sse_when_streamable_is_missing() {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/sse"))
            .respond_with(ResponseTemplate::new(405))
            .mount(&mock)
            .await;
        let endpoint = format!("{}/messages", mock.uri());
        let sse_body = format!(
            "event: endpoint\ndata: {endpoint}\n\n\
             event: message\ndata: {{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocolVersion\":\"2025-03-26\"}}}}\n\n\
             event: message\ndata: {{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"tools\":[{{\"name\":\"auto_sse\"}}]}}}}\n\n"
        );
        Mock::given(method("GET"))
            .and(path("/sse"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse_body),
            )
            .mount(&mock)
            .await;
        Mock::given(method("POST"))
            .and(path("/messages"))
            .respond_with(ResponseTemplate::new(202))
            .mount(&mock)
            .await;

        let client = HttpMcpRemoteClient::new();
        let tools = client
            .list_tools(&server_for(format!("{}/sse", mock.uri()), "auto"))
            .await
            .unwrap();
        assert_eq!(tools[0].name, "auto_sse");
    }
}

#[async_trait]
impl McpRemoteClient for HttpMcpRemoteClient {
    async fn list_tools(&self, server: &McpServerConfig) -> Result<Vec<RemoteTool>> {
        let result = self.rpc(server, "tools/list", json!({})).await?;
        Ok(parse_remote_tools(&result))
    }

    async fn call_tool(
        &self,
        server: &McpServerConfig,
        tool_name: &str,
        arguments: Value,
    ) -> Result<Value> {
        self.rpc(
            server,
            "tools/call",
            json!({ "name": tool_name, "arguments": arguments }),
        )
        .await
    }
}
