use crate::ops::{HostOp, HostReply};
use crate::paths::{discover_socket, token_path_for};
use crate::read_token;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

#[derive(Debug, Clone)]
pub struct HostEndpoint {
    pub socket: PathBuf,
    pub token: String,
}

pub fn discover() -> Result<HostEndpoint, String> {
    let socket = discover_socket().ok_or_else(|| {
        "Agent hôte introuvable. Installe devforge-host sur cette machine (voir le wiki Accès hôte)."
            .to_string()
    })?;
    let token_path = token_path_for(&socket);
    let token = read_token(&token_path).map_err(|_| {
        format!(
            "Jeton de l'agent hôte illisible ({}).",
            token_path.display()
        )
    })?;
    if token.is_empty() {
        return Err("Jeton de l'agent hôte vide.".into());
    }
    Ok(HostEndpoint { socket, token })
}

pub async fn probe() -> Result<HostReply, String> {
    let endpoint = discover()?;
    call(&endpoint, &HostOp::Status).await
}

pub async fn call(endpoint: &HostEndpoint, op: &HostOp) -> Result<HostReply, String> {
    call_at(&endpoint.socket, &endpoint.token, op).await
}

pub async fn call_at(socket: &Path, token: &str, op: &HostOp) -> Result<HostReply, String> {
    let body = serde_json::to_vec(op).map_err(|e| e.to_string())?;
    let mut stream = UnixStream::connect(socket)
        .await
        .map_err(|e| format!("Connexion à l'agent hôte impossible : {e}"))?;
    let header = format!(
        "POST /v1/op HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream
        .write_all(header.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    stream.write_all(&body).await.map_err(|e| e.to_string())?;
    stream.flush().await.map_err(|e| e.to_string())?;

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .await
        .map_err(|e| format!("Réponse de l'agent hôte illisible : {e}"))?;
    parse_http_json(&raw)
}

fn parse_http_json(raw: &[u8]) -> Result<HostReply, String> {
    let text = String::from_utf8_lossy(raw);
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return Err("Réponse HTTP incomplète de l'agent hôte.".into());
    };
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("");
    if status == "401" || status == "403" {
        return Err("L'agent hôte a refusé le jeton.".into());
    }
    if status != "200" {
        let snippet: String = body.chars().take(180).collect();
        return Err(format!("Agent hôte HTTP {status}: {snippet}"));
    }
    serde_json::from_str(body.trim()).map_err(|e| format!("JSON agent hôte invalide : {e}"))
}
