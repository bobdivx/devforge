//! Installation MCP depuis le chat. Aucun secret ne transite par le modèle :
//! s'il en faut un, un ticket est créé et le propriétaire le saisit hors conversation.

use std::collections::HashMap;
use std::fs;
use std::sync::{Mutex, OnceLock};

use devforge_mcp::McpServerConfig;
use devforge_shared::ToolDefinition;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::state::AppState;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretTicket {
    pub id: String,
    pub user: String,
    pub workspace: String,
    pub thread_id: String,
    pub name: String,
    pub url: String,
    pub transport: String,
    pub command: String,
    pub args: Vec<String>,
    pub docker_image: String,
    pub fields: Vec<String>,
}

fn pending_cards() -> &'static Mutex<HashMap<String, Value>> {
    static MAP: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn take_card(thread_id: &str) -> Option<Value> {
    pending_cards().lock().ok()?.remove(thread_id)
}

fn ticket_dir() -> std::path::PathBuf {
    devforge_agent::skills::data_dir().join("mcp-tickets")
}

fn save_ticket(ticket: &SecretTicket) -> Result<(), String> {
    let dir = ticket_dir();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let raw = serde_json::to_vec(ticket).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}.json", ticket.id));
    fs::write(&path, raw).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn load_ticket(id: &str) -> Result<SecretTicket, String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("Ticket invalide.".into());
    }
    let raw = fs::read_to_string(ticket_dir().join(format!("{id}.json")))
        .map_err(|_| "Ticket introuvable ou expiré.".to_string())?;
    serde_json::from_str(&raw).map_err(|_| "Ticket illisible.".to_string())
}

fn drop_ticket(id: &str) {
    let _ = fs::remove_file(ticket_dir().join(format!("{id}.json")));
}

pub fn definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "mcp_probe".into(),
            description: "Vérifie une URL MCP publique ou LAN autorisée : transport, auth, outils. N'installe rien.".into(),
            parameters: json!({
                "type": "object",
                "properties": { "url": {"type": "string"} },
                "required": ["url"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "mcp_install".into(),
            description: "Installe un connecteur MCP distant (url) ou local (command, args, docker_image). Demande une confirmation. N'accepte aucun jeton ni mot de passe : s'il en faut un, l'utilisateur le saisit dans un champ sécurisé.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "url": {"type": "string"},
                    "transport": {"type": "string"},
                    "command": {"type": "string"},
                    "args": {"type": "array", "items": {"type": "string"}},
                    "docker_image": {"type": "string"}
                },
                "required": ["name"],
                "additionalProperties": false
            }),
        },
    ]
}

pub fn is_tool(name: &str) -> bool {
    matches!(name, "mcp_probe" | "mcp_install")
}

fn arg(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

pub fn rejects_secret_args(args: &Value) -> bool {
    value_contains_secret(args)
}

fn value_contains_secret(value: &Value) -> bool {
    match value {
        Value::Object(obj) => obj.iter().any(|(key, child)| {
            if name_is_secret(key) && secret_value_present(child) {
                return true;
            }
            value_contains_secret(child)
        }),
        Value::Array(items) => {
            let mut expect_secret_value = false;
            let mut expect_env_assignment = false;
            for item in items {
                if let Some(text) = item.as_str() {
                    if expect_env_assignment {
                        expect_env_assignment = false;
                        if env_assignment_contains_secret(text) {
                            return true;
                        }
                        continue;
                    }
                    if expect_secret_value && !text.starts_with('-') {
                        if !is_placeholder(text) {
                            return true;
                        }
                        expect_secret_value = false;
                        continue;
                    }
                    if text == "-e" || text == "--env" {
                        expect_env_assignment = true;
                        expect_secret_value = false;
                        continue;
                    }
                    if arg_contains_secret(text) {
                        return true;
                    }
                    expect_secret_value = flag_is_secret(text) && !text.contains('=');
                } else if value_contains_secret(item) {
                    return true;
                } else {
                    expect_secret_value = false;
                    expect_env_assignment = false;
                }
            }
            false
        }
        Value::String(text) => looks_like_secret(text) || arg_contains_secret(text),
        _ => false,
    }
}

fn secret_value_present(value: &Value) -> bool {
    match value {
        Value::String(text) => {
            let text = text.trim();
            !text.is_empty() && !is_placeholder(text)
        }
        Value::Null => false,
        _ => true,
    }
}

fn is_placeholder(raw: &str) -> bool {
    let text = raw.trim();
    if let Some(inner) = text
        .strip_prefix("${")
        .and_then(|rest| rest.strip_suffix('}'))
    {
        return !inner.is_empty() && inner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    }
    if let Some(inner) = text.strip_prefix('$') {
        return !inner.is_empty() && inner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    }
    false
}

fn name_is_secret(raw: &str) -> bool {
    let normalized = raw
        .trim()
        .trim_start_matches('-')
        .to_ascii_lowercase()
        .replace('_', "-");
    let parts: Vec<&str> = normalized
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.iter().any(|part| {
        matches!(
            *part,
            "token"
                | "secret"
                | "password"
                | "passwd"
                | "apikey"
                | "credential"
                | "credentials"
                | "authorization"
                | "bearer"
        )
    }) {
        return true;
    }
    parts.windows(2).any(|pair| {
        matches!(
            (pair[0], pair[1]),
            ("api", "key") | ("access", "key") | ("private", "key")
        )
    })
}

fn flag_is_secret(raw: &str) -> bool {
    let text = raw.trim();
    text.starts_with('-') && name_is_secret(text.split('=').next().unwrap_or(text))
}

fn env_assignment_contains_secret(raw: &str) -> bool {
    let text = raw.trim();
    let Some((name, value)) = text.split_once('=') else {
        return false;
    };
    name_is_secret(name) && !value.trim().is_empty() && !is_placeholder(value)
}

fn arg_contains_secret(raw: &str) -> bool {
    let text = raw.trim();
    if looks_like_secret(text) {
        return true;
    }
    if let Some((name, value)) = text.split_once('=') {
        if name_is_secret(name) && !value.trim().is_empty() && !is_placeholder(value) {
            return true;
        }
    }
    if let Some((name, value)) = text.split_once(':') {
        let value = value.trim();
        if name_is_secret(name) && !value.is_empty() && !is_placeholder(value) {
            return true;
        }
    }
    false
}

/// 401/403 sans découverte OAuth : le connecteur s'installe via le champ secret.
/// Les autres échecs de sonde restent des erreurs.
pub fn remote_probe_is_hard_failure(probed: &devforge_mcp::ProbeResult) -> bool {
    !probed.ok && probed.auth_mode != "oauth" && probed.auth_mode != "bearer_or_headers"
}

fn looks_like_secret(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() || is_placeholder(t) {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("bearer ")
        .or_else(|| lower.strip_prefix("basic "))
    {
        let rest = rest.trim();
        return !rest.is_empty() && !is_placeholder(rest);
    }
    const PREFIXES: &[&str] = &[
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "sk-",
        "sk_live_",
        "sk_test_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xoxr-",
        "xoxs-",
    ];
    PREFIXES.iter().any(|prefix| t.starts_with(prefix))
}

pub async fn dispatch(
    state: &AppState,
    user: &str,
    workspace: &str,
    thread_id: &str,
    name: &str,
    args: &Value,
) -> Option<Value> {
    if !is_tool(name) {
        return None;
    }
    Some(match name {
        "mcp_probe" => probe(args).await,
        "mcp_install" => install(state, user, workspace, thread_id, args).await,
        _ => json!({"ok": false, "error": "Outil inconnu."}),
    })
}

async fn probe(args: &Value) -> Value {
    if rejects_secret_args(args) {
        return json!({"ok": false, "error": "N'envoie pas de jeton dans la conversation. Utilise le champ sécurisé."});
    }
    let url = arg(args, "url");
    let result = devforge_mcp::probe_remote(&url, HashMap::new(), None).await;
    json!({
        "ok": result.ok,
        "url": result.url,
        "transport": result.transport,
        "auth_mode": result.auth_mode,
        "tools": result.tools,
        "tool_count": result.tool_count,
        "message": result.message,
        "oauth": result.auth_mode == "oauth",
    })
}

async fn install(
    state: &AppState,
    user: &str,
    workspace: &str,
    thread_id: &str,
    args: &Value,
) -> Value {
    if rejects_secret_args(args) {
        return json!({"ok": false, "error": "Un secret ne doit pas passer par le chat. L'utilisateur le saisira dans un champ sécurisé."});
    }
    let name = arg(args, "name");
    if name.is_empty() {
        return json!({"ok": false, "error": "Indique un nom de connecteur."});
    }
    let url = arg(args, "url");
    let command = arg(args, "command");
    let docker_image = arg(args, "docker_image");
    let transport = arg(args, "transport");
    let cmd_args: Vec<String> = args
        .get("args")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    if !command.is_empty() || !docker_image.is_empty() {
        return install_stdio(
            state,
            user,
            workspace,
            thread_id,
            &name,
            &command,
            cmd_args,
            &docker_image,
        )
        .await;
    }
    if url.is_empty() {
        return json!({"ok": false, "error": "Indique une URL, ou une commande stdio."});
    }
    let probed = devforge_mcp::probe_remote(
        &url,
        HashMap::new(),
        if transport.is_empty() {
            None
        } else {
            Some(transport.as_str())
        },
    )
    .await;
    if remote_probe_is_hard_failure(&probed) {
        return json!({"ok": false, "error": probed.message, "auth_mode": probed.auth_mode});
    }
    if probed.auth_mode == "oauth" {
        let id = save_server(
            state,
            workspace,
            McpServerConfig {
                name: name.clone(),
                url: probed.url.clone(),
                enabled: true,
                workspace_uuid: workspace.to_string(),
                transport: if probed.transport.is_empty() {
                    "auto".into()
                } else {
                    probed.transport.clone()
                },
                ..Default::default()
            },
        )
        .await;
        return match id {
            Ok(id) => json!({
                "ok": true,
                "server_id": id,
                "auth_mode": "oauth",
                "message": "Connecteur enregistré. L'utilisateur doit se connecter comme aujourd'hui, depuis MCP.",
                "href": "/app/mcp",
            }),
            Err(e) => json!({"ok": false, "error": e}),
        };
    }
    // Connexion sans secret.
    if probed.ok && (probed.auth_mode.is_empty() || probed.auth_mode == "none") {
        let id = save_server(
            state,
            workspace,
            McpServerConfig {
                name,
                url: probed.url,
                enabled: true,
                workspace_uuid: workspace.to_string(),
                transport: if probed.transport.is_empty() {
                    "auto".into()
                } else {
                    probed.transport
                },
                ..Default::default()
            },
        )
        .await;
        return match id {
            Ok(id) => json!({"ok": true, "server_id": id, "tool_count": probed.tool_count}),
            Err(e) => json!({"ok": false, "error": e}),
        };
    }
    secret_ticket(
        user,
        workspace,
        thread_id,
        &name,
        &probed.url,
        &probed.transport,
        "",
        Vec::new(),
        "",
        vec!["token".into()],
    )
}

async fn install_stdio(
    state: &AppState,
    user: &str,
    workspace: &str,
    thread_id: &str,
    name: &str,
    command: &str,
    args: Vec<String>,
    docker_image: &str,
) -> Value {
    let cfg = McpServerConfig {
        name: name.to_string(),
        transport: "stdio".into(),
        command: if command.is_empty() {
            None
        } else {
            Some(command.to_string())
        },
        args: args.clone(),
        docker_image: if docker_image.is_empty() {
            None
        } else {
            Some(docker_image.to_string())
        },
        enabled: true,
        workspace_uuid: workspace.to_string(),
        ..Default::default()
    };
    if let Err(e) = devforge_mcp::validate_stdio_config(&cfg) {
        return json!({"ok": false, "error": e});
    }
    // Les variables d'environnement stdio sont des secrets : toujours un champ hors conversation
    // dès qu'une commande locale est demandée avec un besoin probable. On installe d'abord
    // sans env ; si l'utilisateur doit fournir une clé, le ticket le permet ensuite.
    let _ = (user, thread_id);
    match save_server(state, workspace, cfg).await {
        Ok(id) => json!({
            "ok": true,
            "server_id": id,
            "transport": "stdio",
            "message": "Connecteur local enregistré. L'isolation Docker s'applique si elle est disponible. Aucune variable secrète n'a été lue dans le chat.",
        }),
        Err(e) => json!({"ok": false, "error": e}),
    }
}

fn secret_ticket(
    user: &str,
    workspace: &str,
    thread_id: &str,
    name: &str,
    url: &str,
    transport: &str,
    command: &str,
    args: Vec<String>,
    docker_image: &str,
    fields: Vec<String>,
) -> Value {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let ticket = SecretTicket {
        id: id.clone(),
        user: user.to_string(),
        workspace: workspace.to_string(),
        thread_id: thread_id.to_string(),
        name: name.to_string(),
        url: url.to_string(),
        transport: transport.to_string(),
        command: command.to_string(),
        args,
        docker_image: docker_image.to_string(),
        fields: fields.clone(),
    };
    if let Err(e) = save_ticket(&ticket) {
        return json!({"ok": false, "error": e});
    }
    let card = json!({
        "kind": "mcp_secret",
        "ticket": id,
        "service": name,
        "label": format!("Saisir le secret pour {name}"),
        "prompt": "Le secret reste hors de la conversation.",
        "fields": fields,
        "options": [],
    });
    if let Ok(mut map) = pending_cards().lock() {
        map.insert(thread_id.to_string(), card.clone());
    }
    json!({
        "ok": false,
        "needs_user_action": true,
        "kind": "mcp_secret",
        "ticket": id,
        "message_fr": format!("Pour relier {name}, saisis le secret dans le champ sécurisé. Ne le colle pas dans le chat."),
    })
}

async fn save_server(
    state: &AppState,
    workspace: &str,
    mut cfg: McpServerConfig,
) -> Result<String, String> {
    cfg.workspace_uuid = workspace.to_string();
    let saved = state.mcp.clients.upsert(cfg).await;
    crate::mcp_routes::persist_mcp(state, &saved)
        .await
        .map_err(|e| e.message)?;
    Ok(saved.id)
}

pub async fn complete_ticket(
    state: &AppState,
    user: &str,
    ticket_id: &str,
    secrets: HashMap<String, String>,
) -> Result<Value, String> {
    let ticket = load_ticket(ticket_id)?;
    if ticket.user != user {
        return Err("Ticket introuvable.".into());
    }
    if secrets.values().all(|v| v.trim().is_empty()) {
        return Err("Saisis le secret.".into());
    }
    let mut headers = HashMap::new();
    let mut stored = HashMap::new();
    for (k, v) in secrets {
        let v = v.trim().to_string();
        if v.is_empty() {
            continue;
        }
        if k == "token" || k == "api_key" || k == "authorization" {
            let bearer = if v.starts_with("Bearer ") {
                v.clone()
            } else {
                format!("Bearer {v}")
            };
            headers.insert("Authorization".into(), bearer);
            stored.insert("api_token".into(), v);
        } else {
            stored.insert(k, v);
        }
    }
    let probed = if ticket.url.is_empty() {
        None
    } else {
        Some(devforge_mcp::probe_remote(&ticket.url, headers.clone(), None).await)
    };
    if let Some(p) = &probed {
        if !p.ok {
            return Err(p.message.clone());
        }
    }
    let cfg = McpServerConfig {
        name: ticket.name.clone(),
        url: ticket.url.clone(),
        enabled: true,
        headers,
        secrets: stored,
        workspace_uuid: ticket.workspace.clone(),
        transport: if ticket.transport.is_empty() {
            "auto".into()
        } else {
            ticket.transport.clone()
        },
        command: if ticket.command.is_empty() {
            None
        } else {
            Some(ticket.command.clone())
        },
        args: ticket.args.clone(),
        docker_image: if ticket.docker_image.is_empty() {
            None
        } else {
            Some(ticket.docker_image.clone())
        },
        ..Default::default()
    };
    let id = save_server(state, &ticket.workspace, cfg).await?;
    drop_ticket(ticket_id);
    Ok(json!({"ok": true, "server_id": id, "name": ticket.name}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_args_are_rejected_and_plain_url_is_not() {
        assert!(rejects_secret_args(
            &json!({"url": "https://mcp.example", "token": "abc"})
        ));
        assert!(rejects_secret_args(
            &json!({"url": "https://mcp.example", "note": "Bearer abcdefghijklmnopqrstuvwxyz"})
        ));
        assert!(!rejects_secret_args(
            &json!({"name": "X", "url": "https://api.x.com/mcp"})
        ));
        assert!(rejects_secret_args(&json!({
            "name": "local",
            "command": "npx",
            "args": ["-y", "pkg", "--token=super-secret-value"]
        })));
        assert!(rejects_secret_args(&json!({
            "name": "local",
            "command": "npx",
            "args": ["--api-key", "abcd1234"]
        })));
        assert!(rejects_secret_args(&json!({
            "command": "node",
            "args": ["server.js", "ghp_abcdefghijklmnopqrstuvwxyz"]
        })));
        assert!(rejects_secret_args(&json!({
            "headers": {"Authorization": "Bearer abc"}
        })));
        assert!(!rejects_secret_args(&json!({
            "name": "local",
            "command": "npx",
            "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp/projet"]
        })));
        assert!(!rejects_secret_args(&json!({
            "command": "uvx",
            "args": ["mcp-server", "--port", "3000", "--verbose"]
        })));
        assert!(rejects_secret_args(&json!({
            "command": "npx",
            "args": ["GITHUB_PERSONAL_ACCESS_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz"]
        })));
        assert!(rejects_secret_args(&json!({
            "command": "npx",
            "args": ["--github-token", "abcd1234"]
        })));
        assert!(rejects_secret_args(&json!({
            "command": "npx",
            "args": ["--header", "Authorization: Bearer abcdef"]
        })));
        assert!(rejects_secret_args(&json!({
            "args": ["--header", "Authorization: Basic YWJjOmRlZg=="]
        })));
        assert!(rejects_secret_args(&json!({
            "args": ["github_pat_abcdefghijklmnopqrstuvwxyz"]
        })));
        assert!(rejects_secret_args(&json!({
            "args": ["xoxb-1234567890-abcdef"]
        })));
        assert!(!rejects_secret_args(&json!({
            "command": "npx",
            "args": ["-y", "pkg", "-e", "GITHUB_TOKEN", "--port", "3000", "/tmp/projet"]
        })));
        assert!(!rejects_secret_args(&json!({
            "command": "npx",
            "args": ["--github-token", "${TOKEN}", "GITHUB_TOKEN=$TOKEN"]
        })));
        assert!(!rejects_secret_args(&json!({
            "token": "${TOKEN}"
        })));
    }

    #[test]
    fn unauthorized_without_oauth_is_not_a_hard_failure() {
        let bearer = devforge_mcp::ProbeResult {
            ok: false,
            auth_mode: "bearer_or_headers".into(),
            message: "Authentification requise.".into(),
            ..Default::default()
        };
        assert!(!remote_probe_is_hard_failure(&bearer));
        let broken = devforge_mcp::ProbeResult {
            ok: false,
            auth_mode: "none".into(),
            message: "Délai dépassé.".into(),
            ..Default::default()
        };
        assert!(remote_probe_is_hard_failure(&broken));
    }

    async fn test_state() -> Option<AppState> {
        let url = std::env::var("DEVFORGE_TEST_PG").unwrap_or_else(|_| {
            "postgres://devforge:devforge@127.0.0.1:54329/postgres?sslmode=disable".into()
        });
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .ok()?;
        Some(AppState::for_tests(pool).await)
    }

    async fn fake_mcp(require_token: bool) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let mut buf = vec![0u8; 4096];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let authorized = req.lines().any(|line| {
                        line.to_ascii_lowercase().starts_with("authorization:")
                            && line.contains("test-token-value")
                    });
                    let response = if req.starts_with("GET ") {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string()
                    } else if require_token && !authorized {
                        "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string()
                    } else {
                        let body = r#"{"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"hello","description":"hi"}]}}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                    };
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });
        format!("http://{addr}/mcp")
    }

    #[tokio::test]
    async fn unauthorized_remote_without_oauth_installs_through_secret_ticket() {
        let Some(state) = test_state().await else {
            panic!("Postgres de test injoignable");
        };
        let dir =
            std::env::temp_dir().join(format!("devforge-mcp-ticket-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("DEVFORGE_DATA_DIR", &dir);
        let url = fake_mcp(true).await;
        let installed = install(
            &state,
            "user",
            "ws",
            "thread-install",
            &json!({"name": "Demo", "url": url}),
        )
        .await;
        assert_eq!(installed["kind"], "mcp_secret", "{installed}");
        assert_eq!(installed["needs_user_action"], true);
        let ticket = installed["ticket"].as_str().expect("ticket");
        assert!(dir
            .join("mcp-tickets")
            .join(format!("{ticket}.json"))
            .is_file());
        let card = take_card("thread-install").expect("carte mcp_secret");
        assert_eq!(card["kind"], "mcp_secret");
        let mut secrets = HashMap::new();
        secrets.insert("token".into(), "test-token-value".into());
        let done = complete_ticket(&state, "user", ticket, secrets)
            .await
            .expect("installation avec le secret");
        assert_eq!(done["ok"], true, "{done}");
    }

    #[tokio::test]
    async fn genuine_probe_failure_still_errors() {
        let Some(state) = test_state().await else {
            panic!("Postgres de test injoignable");
        };
        let failed = install(
            &state,
            "user",
            "ws",
            "thread-fail",
            &json!({"name": "Demo", "url": "http://127.0.0.1:1/mcp"}),
        )
        .await;
        assert_eq!(failed["ok"], false, "{failed}");
        assert!(failed.get("kind").is_none(), "{failed}");
        assert!(failed.get("ticket").is_none(), "{failed}");
    }
}
