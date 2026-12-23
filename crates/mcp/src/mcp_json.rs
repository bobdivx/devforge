//! Import des blocs `mcp.json` Cursor / Claude Desktop (`{"mcpServers":{...}}`).

use crate::stdio::validate_stdio_config;
use crate::McpServerConfig;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ImportedRemote {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub transport: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ImportedStdio {
    pub name: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub docker_image: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SkippedStdio {
    pub name: String,
    pub command: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct McpJsonImport {
    pub remote: Vec<ImportedRemote>,
    #[serde(default)]
    pub stdio: Vec<ImportedStdio>,
    pub skipped_stdio: Vec<SkippedStdio>,
    pub skipped_other: Vec<String>,
}

fn parse_string_map(value: Option<&Value>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if let Some(obj) = value.and_then(|v| v.as_object()) {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                out.insert(k.clone(), s.to_string());
            } else if v.is_number() || v.is_boolean() {
                out.insert(k.clone(), v.to_string());
            }
        }
    }
    out
}

fn parse_args(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| {
                v.as_str().map(str::to_string).or_else(|| {
                    if v.is_number() || v.is_boolean() {
                        Some(v.to_string())
                    } else {
                        None
                    }
                })
            })
            .collect(),
        Some(Value::String(s)) => s.split_whitespace().map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

/// Parse un document mcp.json. Les entrées stdio sont importées nativement.
pub fn parse_mcp_json(raw: &str) -> Result<McpJsonImport, String> {
    let value: Value =
        serde_json::from_str(raw.trim()).map_err(|e| format!("JSON invalide : {e}"))?;
    parse_mcp_json_value(&value)
}

pub fn parse_mcp_json_value(value: &Value) -> Result<McpJsonImport, String> {
    let servers = value
        .get("mcpServers")
        .or_else(|| value.get("mcp_servers"))
        .or_else(|| value.get("servers"))
        .cloned()
        .unwrap_or_else(|| value.clone());
    let Some(map) = servers.as_object() else {
        return Err("Attendu un objet mcpServers.".into());
    };
    let mut out = McpJsonImport::default();
    for (name, entry) in map {
        if !entry.is_object() {
            out.skipped_other
                .push(format!("{name} : entrée ignorée (pas un objet)"));
            continue;
        }
        let command = entry
            .get("command")
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let docker_image = entry
            .get("docker_image")
            .or_else(|| entry.get("image"))
            .and_then(|c| c.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if !command.is_empty() || docker_image.is_some() {
            let imported = ImportedStdio {
                name: name.clone(),
                command: command.clone(),
                args: parse_args(entry.get("args")),
                env: parse_string_map(entry.get("env")),
                docker_image: docker_image.clone(),
            };
            let probe = McpServerConfig {
                name: name.clone(),
                transport: "stdio".into(),
                command: if command.is_empty() {
                    None
                } else {
                    Some(command.clone())
                },
                args: imported.args.clone(),
                env: imported.env.clone(),
                docker_image: docker_image.clone(),
                ..Default::default()
            };
            if let Err(reason) = validate_stdio_config(&probe) {
                out.skipped_stdio.push(SkippedStdio {
                    name: name.clone(),
                    command,
                    reason,
                });
                continue;
            }
            out.stdio.push(imported);
            continue;
        }
        let url = entry
            .get("url")
            .or_else(|| entry.get("serverUrl"))
            .or_else(|| entry.get("httpUrl"))
            .and_then(|u| u.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if url.is_empty() {
            out.skipped_other
                .push(format!("{name} : ni url ni command"));
            continue;
        }
        let mut headers = HashMap::new();
        if let Some(h) = entry.get("headers").and_then(|v| v.as_object()) {
            for (k, v) in h {
                if let Some(s) = v.as_str() {
                    headers.insert(k.clone(), s.to_string());
                }
            }
        }
        if let Some(auth) = entry.get("auth") {
            if let Some(token) = auth
                .get("token")
                .or_else(|| auth.get("bearer"))
                .and_then(|t| t.as_str())
            {
                headers
                    .entry("Authorization".into())
                    .or_insert_with(|| format!("Bearer {token}"));
            }
        }
        let transport = entry
            .get("transport")
            .or_else(|| entry.get("type"))
            .and_then(|t| t.as_str())
            .map(|t| match t.to_ascii_lowercase().as_str() {
                "sse" => "sse".to_string(),
                "http" | "streamable-http" | "streamable_http" | "streamablehttp" => {
                    "streamable_http".to_string()
                }
                "stdio" => "stdio".to_string(),
                _ => "auto".to_string(),
            })
            .unwrap_or_else(|| {
                if url.to_ascii_lowercase().contains("/sse") {
                    "sse".into()
                } else {
                    "auto".into()
                }
            });
        out.remote.push(ImportedRemote {
            name: name.clone(),
            url,
            headers,
            transport,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_remote_and_stdio() {
        let raw = r#"{
          "mcpServers": {
            "github": {
              "url": "https://api.githubcopilot.com/mcp/",
              "headers": { "Authorization": "Bearer ghp_secret_value_xxxx" }
            },
            "legacy": { "url": "https://mcp.example/sse", "type": "sse" },
            "local": {
              "command": "npx",
              "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"],
              "env": { "API_TOKEN": "stdio-secret-value" }
            }
          }
        }"#;
        let parsed = parse_mcp_json(raw).unwrap();
        assert_eq!(parsed.remote.len(), 2);
        assert_eq!(parsed.stdio.len(), 1);
        assert!(parsed.skipped_stdio.is_empty());
        assert_eq!(parsed.stdio[0].command, "npx");
        assert_eq!(
            parsed.stdio[0].env.get("API_TOKEN").map(String::as_str),
            Some("stdio-secret-value")
        );
        let github = parsed.remote.iter().find(|r| r.name == "github").unwrap();
        assert_eq!(
            github.headers.get("Authorization").map(String::as_str),
            Some("Bearer ghp_secret_value_xxxx")
        );
        let legacy = parsed.remote.iter().find(|r| r.name == "legacy").unwrap();
        assert_eq!(legacy.transport, "sse");
    }

    #[test]
    fn skips_stdio_shell_injection() {
        let raw = r#"{
          "mcpServers": {
            "bad": { "command": "bash", "args": ["-c", "npx foo"] }
          }
        }"#;
        let parsed = parse_mcp_json(raw).unwrap();
        assert!(parsed.stdio.is_empty());
        assert_eq!(parsed.skipped_stdio.len(), 1);
        assert!(parsed.skipped_stdio[0]
            .reason
            .to_lowercase()
            .contains("shell"));
    }

    #[test]
    fn rejects_invalid_json() {
        assert!(parse_mcp_json("{nope").is_err());
    }
}
