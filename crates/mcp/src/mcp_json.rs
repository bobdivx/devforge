//! Import des blocs `mcp.json` Cursor / Claude Desktop (`{"mcpServers":{...}}`).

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
pub struct SkippedStdio {
    pub name: String,
    pub command: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct McpJsonImport {
    pub remote: Vec<ImportedRemote>,
    pub skipped_stdio: Vec<SkippedStdio>,
    pub skipped_other: Vec<String>,
}

const STDIO_NEXT: &str =
    "Les serveurs stdio (command/npx/uvx/Docker) seront pris en charge dans la prochaine mise à jour.";

/// Parse un document mcp.json. N'échoue pas sur les entrées stdio.
pub fn parse_mcp_json(raw: &str) -> Result<McpJsonImport, String> {
    let value: Value = serde_json::from_str(raw.trim()).map_err(|e| format!("JSON invalide : {e}"))?;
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
        if let Some(cmd) = entry.get("command").and_then(|c| c.as_str()) {
            out.skipped_stdio.push(SkippedStdio {
                name: name.clone(),
                command: cmd.to_string(),
                reason: STDIO_NEXT.into(),
            });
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
    fn imports_remote_and_reports_stdio() {
        let raw = r#"{
          "mcpServers": {
            "github": {
              "url": "https://api.githubcopilot.com/mcp/",
              "headers": { "Authorization": "Bearer ghp_secret_value_xxxx" }
            },
            "legacy": { "url": "https://mcp.example/sse", "type": "sse" },
            "local": { "command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem"] }
          }
        }"#;
        let parsed = parse_mcp_json(raw).unwrap();
        assert_eq!(parsed.remote.len(), 2);
        assert_eq!(parsed.skipped_stdio.len(), 1);
        assert_eq!(parsed.skipped_stdio[0].command, "npx");
        assert!(parsed.skipped_stdio[0].reason.contains("prochaine"));
        let github = parsed.remote.iter().find(|r| r.name == "github").unwrap();
        assert_eq!(
            github.headers.get("Authorization").map(String::as_str),
            Some("Bearer ghp_secret_value_xxxx")
        );
        let legacy = parsed.remote.iter().find(|r| r.name == "legacy").unwrap();
        assert_eq!(legacy.transport, "sse");
    }

    #[test]
    fn rejects_invalid_json() {
        assert!(parse_mcp_json("{nope").is_err());
    }
}
