//! Pièces jointes, cartes à choix et tours d'assistant.
//! Aucun secret, aucun nom de fournisseur : le modèle est choisi ailleurs.

use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::{json, Value};

pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;

pub fn files_root() -> PathBuf {
    devforge_cluster::data_dir().join("assistant-files")
}

/// Identifiant de fichier : hexadécimal et tirets, assez long pour un uuid.
pub fn safe_id(raw: &str) -> Option<String> {
    let t = raw.trim();
    if !(8..=80).contains(&t.len()) {
        return None;
    }
    if t.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        Some(t.to_string())
    } else {
        None
    }
}

pub fn file_path(root: &Path, user: &str, id: &str) -> Option<PathBuf> {
    Some(root.join(safe_id(user)?).join(safe_id(id)?))
}

pub fn clean_file_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("fichier");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != '\'' && *c != ';')
        .take(80)
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').trim();
    if cleaned.is_empty() {
        "fichier".into()
    } else {
        cleaned.to_string()
    }
}

pub fn clean_mime(raw: &str) -> String {
    let t = raw.trim().to_ascii_lowercase();
    if t.len() > 80 || t.matches('/').count() != 1 {
        return "application/octet-stream".into();
    }
    if t.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '+' | '-' | '.'))
    {
        t
    } else {
        "application/octet-stream".into()
    }
}

pub fn decode_file(data: &str) -> Result<Vec<u8>, &'static str> {
    let trimmed = data.trim();
    let payload = trimmed.rsplit(',').next().unwrap_or(trimmed);
    let cleaned: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.is_empty() {
        return Err("Fichier vide.");
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned.as_bytes())
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(cleaned.as_bytes()))
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(cleaned.as_bytes()))
        .map_err(|_| "Fichier illisible.")?;
    if bytes.is_empty() {
        return Err("Fichier vide.");
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Err("Fichier trop lourd.");
    }
    Ok(bytes)
}

/// Texte vu par le modèle : le message, puis les noms de fichiers. Jamais les octets.
pub fn model_user_text(content: &str, names: &[String]) -> String {
    let mut s = content.trim().to_string();
    if !names.is_empty() {
        if !s.is_empty() {
            s.push('\n');
        }
        s.push_str("Fichiers : ");
        s.push_str(&names.join(", "));
    }
    if s.is_empty() {
        "…".into()
    } else {
        s
    }
}

pub fn attachment_names(raw: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    v.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.get("name").and_then(|n| n.as_str()).map(clean_file_name))
                .filter(|n| n != "fichier" || item_has_name(arr))
                .take(8)
                .collect()
        })
        .unwrap_or_default()
}

fn item_has_name(arr: &[Value]) -> bool {
    arr.iter().any(|item| item.get("name").and_then(|n| n.as_str()).is_some())
}

/// Retire un bloc ```df-card et le transforme en carte à choix, sinon laisse le texte.
pub fn split_cards(content: &str) -> (String, Value) {
    let fence = "```df-card";
    let Some(start) = content.find(fence) else {
        return (content.trim().to_string(), json!([]));
    };
    let after = content[start + fence.len()..].trim_start_matches(['\n', '\r']);
    let Some(end) = after.find("```") else {
        return (content.trim().to_string(), json!([]));
    };
    let raw = after[..end].trim();
    let parsed: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    let card = normalize_card(&parsed);
    let mut visible = content[..start].trim().to_string();
    let rest = after[end + 3..].trim();
    if !rest.is_empty() {
        if !visible.is_empty() {
            visible.push('\n');
        }
        visible.push_str(rest);
    }
    let cards = if card.is_null() { json!([]) } else { json!([card]) };
    (visible.trim().to_string(), cards)
}

fn normalize_card(v: &Value) -> Value {
    match v.get("kind").and_then(|k| k.as_str()) {
        Some("connect_mcp") => normalize_connect(v),
        Some("mcp_secret") => normalize_secret(v),
        Some("choice") => normalize_choice(v),
        _ => Value::Null,
    }
}

fn clip(raw: &str, max: usize) -> String {
    raw.trim().chars().take(max).collect()
}

fn normalize_connect(v: &Value) -> Value {
    let service = clip(v.get("service").and_then(|s| s.as_str()).unwrap_or(""), 40);
    let label_raw = v.get("label").and_then(|s| s.as_str()).unwrap_or("");
    let label = if label_raw.trim().is_empty() {
        if service.is_empty() {
            "Connecter le service".into()
        } else {
            format!("Connecter {service}")
        }
    } else {
        clip(label_raw, 80)
    };
    if service.is_empty() && label.is_empty() {
        return Value::Null;
    }
    let preset = clip(v.get("preset_id").and_then(|s| s.as_str()).unwrap_or(""), 40);
    let url = clip(v.get("url").and_then(|s| s.as_str()).unwrap_or(""), 240);
    let href_raw = v.get("href").and_then(|s| s.as_str()).unwrap_or("/app/mcp");
    let href = if href_raw.starts_with("/app/") {
        clip(href_raw, 120)
    } else {
        "/app/mcp".into()
    };
    json!({
        "kind": "connect_mcp",
        "service": service,
        "preset_id": preset,
        "url": url,
        "label": label,
        "href": href,
        "prompt": label,
        "options": [],
    })
}

fn normalize_secret(v: &Value) -> Value {
    let ticket = clip(v.get("ticket").and_then(|s| s.as_str()).unwrap_or(""), 64);
    if ticket.is_empty() || !ticket.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Value::Null;
    }
    let service = clip(v.get("service").and_then(|s| s.as_str()).unwrap_or(""), 40);
    let label = clip(
        v.get("label").and_then(|s| s.as_str()).unwrap_or("Saisir le secret"),
        80,
    );
    json!({
        "kind": "mcp_secret",
        "ticket": ticket,
        "service": service,
        "label": label,
        "prompt": "Le secret reste hors de la conversation.",
        "options": [],
    })
}

fn normalize_choice(v: &Value) -> Value {
    if v.get("kind").and_then(|k| k.as_str()) != Some("choice") {
        return Value::Null;
    }
    let prompt = v.get("prompt").and_then(|p| p.as_str()).unwrap_or("").trim();
    let Some(options) = v.get("options").and_then(|o| o.as_array()) else {
        return Value::Null;
    };
    let opts: Vec<Value> = options
        .iter()
        .filter_map(|o| {
            let label = o.get("label").and_then(|l| l.as_str()).unwrap_or("").trim();
            if label.is_empty() || label.chars().count() > 80 {
                return None;
            }
            let id_raw = o.get("id").and_then(|i| i.as_str()).unwrap_or("").trim();
            let id: String = if id_raw.is_empty() {
                label
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .take(24)
                    .collect()
            } else {
                id_raw.chars().take(40).collect()
            };
            if id.is_empty() {
                return None;
            }
            let label: String = label.chars().take(80).collect();
            Some(json!({"id": id, "label": label}))
        })
        .take(4)
        .collect();
    if prompt.is_empty() || opts.len() < 2 {
        return Value::Null;
    }
    let prompt: String = prompt.chars().take(180).collect();
    json!({"kind":"choice","prompt": prompt, "options": opts})
}

pub fn card_prompts(raw: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    v.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    c.get("prompt")
                        .or_else(|| c.get("label"))
                        .and_then(|p| p.as_str())
                        .map(|s| s.to_string())
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Modèle de bot : apparence et routines, sans jeton ni adresse de webhook.
pub fn template_body(name: &str, shape: &str, color: &str, routines: &[(String, String, String, String)]) -> Value {
    json!({
        "name": name,
        "shape": shape,
        "color": color,
        "routines": routines.iter().map(|(n, prompt, cron, timezone)| json!({
            "name": n,
            "prompt": prompt,
            "cron": cron,
            "timezone": timezone,
        })).collect::<Vec<_>>(),
    })
}

pub fn activity_json(turns: &[(String, String, String)]) -> Value {
    json!({
        "running": !turns.is_empty(),
        "turns": turns.iter().map(|(id, status, kind)| json!({
            "id": id,
            "status": status,
            "kind": kind,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_reject_paths_and_oversize_payloads() {
        assert!(safe_id("../etc/passwd").is_none());
        assert!(safe_id("short").is_none());
        assert!(safe_id("abc12345-def").is_some());
        assert!(file_path(Path::new("/data"), "user/../x", "abc12345").is_none());
        assert_eq!(clean_file_name("../../photo.jpg"), "photo.jpg");
        assert_eq!(clean_file_name("a\".png"), "a.png");
        assert_eq!(clean_mime("image/png"), "image/png");
        assert_eq!(clean_mime("text/plain; charset=utf-8"), "application/octet-stream");
        let small = base64::engine::general_purpose::STANDARD.encode(b"hello");
        assert_eq!(decode_file(&format!("data:text/plain;base64,{small}")).unwrap(), b"hello");
        assert!(decode_file("@@@").is_err());
        let huge = "A".repeat((MAX_FILE_BYTES + 8) / 3 * 4 + 8);
        assert_eq!(decode_file(&huge), Err("Fichier trop lourd."));
    }

    #[test]
    fn choice_card_is_stripped_from_the_visible_reply() {
        let raw = "Voilà.\n```df-card\n{\"kind\":\"choice\",\"prompt\":\"On y va ?\",\"options\":[{\"id\":\"go\",\"label\":\"On y va\"},{\"id\":\"wait\",\"label\":\"Plus tard\"}]}\n```\n";
        let (visible, cards) = split_cards(raw);
        assert_eq!(visible, "Voilà.");
        assert_eq!(cards[0]["prompt"], "On y va ?");
        assert_eq!(cards[0]["options"][1]["label"], "Plus tard");
        let (plain, empty) = split_cards("Juste un texte.");
        assert_eq!(plain, "Juste un texte.");
        assert_eq!(empty, json!([]));
        let broken = "```df-card\n{\"kind\":\"choice\",\"prompt\":\"?\",\"options\":[{\"id\":\"a\",\"label\":\"Seul\"}]}\n```";
        assert!(split_cards(broken).1.as_array().unwrap().is_empty());
        let connect = "X n'est pas relié.\n```df-card\n{\"kind\":\"connect_mcp\",\"service\":\"X\",\"preset_id\":\"x\",\"url\":\"https://api.x.com/mcp\",\"label\":\"Connecter X\"}\n```";
        let (visible, cards) = split_cards(connect);
        assert_eq!(visible, "X n'est pas relié.");
        assert_eq!(cards[0]["kind"], "connect_mcp");
        assert_eq!(cards[0]["label"], "Connecter X");
        assert_eq!(cards[0]["href"], "/app/mcp");
        let evil = "```df-card\n{\"kind\":\"connect_mcp\",\"service\":\"X\",\"href\":\"https://evil.example\"}\n```";
        assert_eq!(split_cards(evil).1[0]["href"], "/app/mcp");
    }

    #[test]
    fn template_keeps_routines_and_drops_secrets() {
        let body = template_body(
            "Brise",
            "pebble",
            "teal",
            &[("Matin".into(), "dis bonjour".into(), "0 8 * * *".into(), "Europe/Paris".into())],
        );
        let text = body.to_string();
        assert!(text.contains("dis bonjour"));
        assert!(!text.contains("webhook"));
        assert!(!text.contains("token"));
        assert!(!text.contains("secret"));
        assert_eq!(model_user_text("salut", &["photo.jpg".into()]), "salut\nFichiers : photo.jpg");
        assert_eq!(model_user_text("  ", &[]), "…");
        let turns = vec![("t1".into(), "running".into(), "chat".into())];
        assert_eq!(activity_json(&turns)["running"], true);
        assert_eq!(activity_json(&[])["running"], false);
    }
}
