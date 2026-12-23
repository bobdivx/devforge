//! Transport MCP historique : GET SSE (`event: endpoint`) puis POST JSON-RPC.

use crate::http_client::HttpMcpRemoteClient;
use crate::McpServerConfig;
use devforge_shared::{DevForgeError, Result};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{oneshot, Mutex};

/// Session SSE ouverte : le GET reste vivant pendant les POST.
pub struct SseSession {
    endpoint: String,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    buffered: Arc<Mutex<HashMap<u64, Value>>>,
    _reader: tokio::task::JoinHandle<()>,
}

impl SseSession {
    pub async fn connect(http: &reqwest::Client, server: &McpServerConfig) -> Result<Self> {
        if server.url.trim().is_empty() {
            return Err(DevForgeError::Message(
                "URL MCP vide — configure l’endpoint du serveur".into(),
            ));
        }
        let mut req = http
            .get(&server.url)
            .header("Accept", "text/event-stream")
            .header("Cache-Control", "no-cache");
        req = HttpMcpRemoteClient::apply_auth_headers(req, server, None);
        let res = req
            .send()
            .await
            .map_err(|e| DevForgeError::Message(format!("MCP SSE GET {}: {e}", server.url)))?;
        let status = res.status();
        if !status.is_success() {
            let text = res.text().await.unwrap_or_default();
            return Err(DevForgeError::Message(format!(
                "MCP {} SSE → HTTP {status}: {}",
                server.name,
                text.chars().take(200).collect::<String>()
            )));
        }

        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let pending_reader = pending.clone();
        let buffered: Arc<Mutex<HashMap<u64, Value>>> = Arc::new(Mutex::new(HashMap::new()));
        let buffered_reader = buffered.clone();
        let (endpoint_tx, endpoint_rx) = oneshot::channel::<String>();
        let origin = crate::oauth::origin_of(&server.url).unwrap_or_default();
        let mut stream = res.bytes_stream();

        let reader = tokio::spawn(async move {
            let mut buf = String::new();
            let mut event_name = String::new();
            let mut data = String::new();
            let mut endpoint_tx = Some(endpoint_tx);
            while let Some(chunk) = stream.next().await {
                let Ok(bytes) = chunk else { break };
                buf.push_str(&String::from_utf8_lossy(&bytes));
                while let Some(idx) = buf.find('\n') {
                    let mut line = buf[..idx].to_string();
                    buf.drain(..=idx);
                    if line.ends_with('\r') {
                        line.pop();
                    }
                    if line.is_empty() {
                        if !data.is_empty() || !event_name.is_empty() {
                            dispatch_sse_event(
                                &event_name,
                                data.trim(),
                                &origin,
                                &mut endpoint_tx,
                                &pending_reader,
                                &buffered_reader,
                            )
                            .await;
                        }
                        event_name.clear();
                        data.clear();
                        continue;
                    }
                    if let Some(rest) = line.strip_prefix("event:") {
                        event_name = rest.trim().to_string();
                    } else if let Some(rest) = line.strip_prefix("data:") {
                        if !data.is_empty() {
                            data.push('\n');
                        }
                        data.push_str(rest.trim_start());
                    }
                }
            }
        });

        let endpoint = tokio::time::timeout(std::time::Duration::from_secs(12), endpoint_rx)
            .await
            .map_err(|_| DevForgeError::Message("SSE MCP : event endpoint trop lent".into()))?
            .map_err(|_| DevForgeError::Message("SSE MCP : flux fermé avant endpoint".into()))?;

        Ok(Self {
            endpoint,
            pending,
            buffered,
            _reader: reader,
        })
    }

    pub async fn rpc(
        &self,
        http: &reqwest::Client,
        server: &McpServerConfig,
        method: &str,
        params: Value,
        id: u64,
    ) -> Result<Value> {
        if let Some(reply) = self.buffered.lock().await.remove(&id) {
            if let Some(err) = reply.get("error") {
                return Err(DevForgeError::Message(format!("MCP error: {err}")));
            }
            return Ok(reply.get("result").cloned().unwrap_or(reply));
        }
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        if let Some(reply) = self.buffered.lock().await.remove(&id) {
            self.pending.lock().await.remove(&id);
            if let Some(err) = reply.get("error") {
                return Err(DevForgeError::Message(format!("MCP error: {err}")));
            }
            return Ok(reply.get("result").cloned().unwrap_or(reply));
        }
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        post_sse_message(http, server, &self.endpoint, &body).await?;
        if let Some(reply) = self.buffered.lock().await.remove(&id) {
            self.pending.lock().await.remove(&id);
            if let Some(err) = reply.get("error") {
                return Err(DevForgeError::Message(format!("MCP error: {err}")));
            }
            return Ok(reply.get("result").cloned().unwrap_or(reply));
        }
        let reply = tokio::time::timeout(std::time::Duration::from_secs(30), rx)
            .await
            .map_err(|_| DevForgeError::Message(format!("SSE MCP : timeout {method}")))?
            .map_err(|_| DevForgeError::Message(format!("SSE MCP : réponse {method} perdue")))?;
        if let Some(err) = reply.get("error") {
            return Err(DevForgeError::Message(format!("MCP error: {err}")));
        }
        Ok(reply.get("result").cloned().unwrap_or(reply))
    }

    pub async fn notify(
        &self,
        http: &reqwest::Client,
        server: &McpServerConfig,
        method: &str,
        params: Value,
    ) -> Result<()> {
        let body = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        post_sse_message(http, server, &self.endpoint, &body).await
    }
}

async fn dispatch_sse_event(
    event_name: &str,
    data: &str,
    origin: &str,
    endpoint_tx: &mut Option<oneshot::Sender<String>>,
    pending: &Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    buffered: &Arc<Mutex<HashMap<u64, Value>>>,
) {
    if data.is_empty() {
        return;
    }
    let is_endpoint = event_name.eq_ignore_ascii_case("endpoint")
        || (event_name.is_empty() && !data.starts_with('{') && data.contains('/'));
    if is_endpoint {
        if let Some(tx) = endpoint_tx.take() {
            let _ = tx.send(resolve_endpoint(origin, data));
        }
        return;
    }
    if let Ok(v) = serde_json::from_str::<Value>(data) {
        if let Some(id) = jsonrpc_id(&v) {
            if let Some(tx) = pending.lock().await.remove(&id) {
                let _ = tx.send(v);
            } else {
                buffered.lock().await.insert(id, v);
            }
        }
    }
}

fn jsonrpc_id(v: &Value) -> Option<u64> {
    match v.get("id") {
        Some(Value::Number(n)) => n.as_u64(),
        Some(Value::String(s)) => s.parse().ok(),
        _ => None,
    }
}

pub fn resolve_endpoint(origin: &str, data: &str) -> String {
    let data = data.trim();
    if data.starts_with("http://") || data.starts_with("https://") {
        return data.to_string();
    }
    if data.starts_with('/') {
        format!("{}{data}", origin.trim_end_matches('/'))
    } else {
        format!("{}/{}", origin.trim_end_matches('/'), data)
    }
}

async fn post_sse_message(
    http: &reqwest::Client,
    server: &McpServerConfig,
    endpoint: &str,
    body: &Value,
) -> Result<()> {
    let body_bytes = serde_json::to_vec(body)
        .map_err(|e| DevForgeError::Message(format!("Sérialisation JSON-RPC: {e}")))?;
    let mut req = http
        .post(endpoint)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .body(body_bytes);
    req = HttpMcpRemoteClient::apply_auth_headers(req, server, None);
    let res = req
        .send()
        .await
        .map_err(|e| DevForgeError::Message(format!("MCP SSE POST {endpoint}: {e}")))?;
    let status = res.status();
    if !(status.is_success() || status.as_u16() == 202) {
        let text = res.text().await.unwrap_or_default();
        return Err(DevForgeError::Message(format!(
            "MCP {} SSE POST → HTTP {status}: {}",
            server.name,
            text.chars().take(200).collect::<String>()
        )));
    }
    Ok(())
}

/// Handshake SSE + méthode.
pub async fn sse_rpc(
    http: &reqwest::Client,
    server: &McpServerConfig,
    method: &str,
    params: Value,
) -> Result<Value> {
    let session = SseSession::connect(http, server).await?;
    let _ = session
        .rpc(
            http,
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
            1,
        )
        .await?;
    let _ = session
        .notify(http, server, "notifications/initialized", json!({}))
        .await;
    session.rpc(http, server, method, params, 2).await
}

pub fn looks_like_sse_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("/sse") || lower.ends_with("sse")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_endpoint() {
        assert_eq!(
            resolve_endpoint("https://mcp.example", "/messages?sessionId=abc"),
            "https://mcp.example/messages?sessionId=abc"
        );
        assert_eq!(
            resolve_endpoint("https://mcp.example", "https://other/messages"),
            "https://other/messages"
        );
    }

    #[test]
    fn detects_sse_urls() {
        assert!(looks_like_sse_url("https://mcp.neon.tech/sse"));
        assert!(!looks_like_sse_url("https://mcp.neon.tech/mcp"));
    }
}
