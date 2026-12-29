//! Décision d'accord humain avant un outil qui modifie, supprime, déploie, exécute ou envoie.

use serde_json::Value;

/// Surcharge par utilisateur. `key` = `local:<outil>` ou `<serveur>:<outil distant>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPolicy {
    pub key: String,
    pub requires_approval: bool,
}

const READ_VERBS: &[&str] = &[
    "list", "get", "search", "read", "find", "fetch", "query", "describe", "show", "status",
    "health", "check", "inspect",
];

const WRITE_TOKENS: &[&str] = &[
    "delete", "remove", "drop", "write", "create", "update", "patch", "send", "deploy", "exec",
    "shell", "run", "trigger", "publish", "upsert", "trash", "destroy", "cancel", "merge", "push",
    "insert", "set", "post", "put", "restart", "stop", "start", "reboot", "format", "wipe",
    "unlink", "revoke", "call", "turn", "notify", "message", "mail", "sms",
];

/// Outils locaux de l'assistant qui ne changent rien.
const LOCAL_READ: &[&str] = &[
    "memory_search",
    "list_projects",
    "get_project",
    "mcp_list_servers",
    "mcp_list_tools",
    "routine_list",
    "routine_runs",
    "web_search",
    "web_fetch",
    // Calcul local dans un bac à sable : aucun accès hôte.
    "run_python",
    // Une veille se crée tout de suite : elle se modifie ou se retire ensuite.
    "routine_upsert",
    // L'utilisateur demande explicitement de lancer ou de rattraper une veille.
    "run_routine_now",
    "list_deployments",
    "get_deployment_logs",
    "get_container_logs",
    "list_env_vars",
    "list_project_domains",
    "http_smoke",
    "list_project_files",
    "read_project_file",
    "read_github_file",
    "github_list_prs",
    "local_preview_status",
    "list_project_agents",
    "list_agent_messages",
    "run_application_tests",
    "review_project_security",
    "list_nodes",
    "list_skills",
    "load_skill",
    "mcp_probe",
];

/// Outils locaux qui écrivent, effacent ou lancent quelque chose.
const LOCAL_WRITE: &[&str] = &[
    "memory_write",
    "memory_forget",
    "routine_delete",
    "routine_trigger",
    "upsert_env_var",
    "trigger_deploy",
    "cancel_deployment",
    "create_project",
    "write_project_file",
    "web_save",
    "start_local_preview",
    "stop_local_preview",
    "run_workdir_command",
    "create_project_agent",
    "node_exec",
    "node_list_files",
    "node_read_file",
    "node_write_file",
    "node_mkdir",
    "node_move",
    "node_delete",
    "install_skill",
    "create_skill",
    "edit_skill",
    "remove_skill",
    "mcp_install",
];

fn tokens(name: &str) -> Vec<String> {
    name.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Un nom d'outil distant est-il une lecture ?
pub fn remote_is_read(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    if n.is_empty() {
        return false;
    }
    if remote_is_write(&n) {
        return false;
    }
    let parts = tokens(&n);
    let first = parts.first().map(String::as_str).unwrap_or("");
    READ_VERBS.contains(&first)
        || READ_VERBS.iter().any(|v| n == *v || n.starts_with(&format!("{v}_")) || n.starts_with(&format!("{v}-")))
}

/// Un nom d'outil distant est-il une mutation, une commande ou un envoi ?
pub fn remote_is_write(name: &str) -> bool {
    let parts = tokens(name);
    parts.iter().any(|t| WRITE_TOKENS.contains(&t.as_str()))
}

fn arg_str<'a>(args: &'a Value, keys: &[&str]) -> &'a str {
    for k in keys {
        if let Some(s) = args.get(*k).and_then(|v| v.as_str()) {
            let s = s.trim();
            if !s.is_empty() {
                return s;
            }
        }
    }
    ""
}

/// Clé de politique et libellé court (sans valeurs d'arguments).
pub fn policy_key(tool: &str, args: &Value) -> (String, String) {
    if tool == "mcp_call_tool" {
        let server = arg_str(args, &["server", "server_id", "mcp"]);
        let remote = arg_str(args, &["tool", "tool_name", "name"]);
        let remote = if remote.is_empty() { "outil" } else { remote };
        let key = if server.is_empty() {
            format!("mcp:{remote}")
        } else {
            format!("{server}:{remote}")
        };
        let label = if server.is_empty() {
            format!("« {remote} »")
        } else {
            format!("« {remote} » sur « {server} »")
        };
        return (key, label);
    }
    (format!("local:{tool}"), format!("« {tool} »"))
}

fn override_for<'a>(key: &str, policies: &'a [ToolPolicy]) -> Option<&'a ToolPolicy> {
    policies.iter().find(|p| p.key == key)
}

/// Faut-il un accord explicite avant d'exécuter ?
/// Une surcharge utilisateur gagne sur le défaut. Sans surcharge : les lectures passent,
/// les écritures / suppressions / commandes / envois et les outils MCP inconnus attendent.
pub fn requires_approval(tool: &str, args: &Value, policies: &[ToolPolicy]) -> bool {
    let (key, _) = policy_key(tool, args);
    if let Some(p) = override_for(&key, policies) {
        return p.requires_approval;
    }
    if tool == "mcp_call_tool" {
        // `local:mcp_call_tool` couvre tous les appels distants quand aucune clé
        // `serveur:outil` ne les remplace. La clé précise a déjà gagné au-dessus.
        if let Some(p) = override_for("local:mcp_call_tool", policies) {
            return p.requires_approval;
        }
        let remote = arg_str(args, &["tool", "tool_name", "name"]);
        if remote.is_empty() {
            return true;
        }
        if remote_is_write(remote) {
            return true;
        }
        return !remote_is_read(remote);
    }
    if LOCAL_READ.contains(&tool) {
        return false;
    }
    if LOCAL_WRITE.contains(&tool) {
        return true;
    }
    // Outil inconnu : on demande, par prudence.
    true
}

/// Texte de la carte d'accord.
/// Les autres outils n'affichent pas les arguments (ils peuvent porter un secret).
/// Une action sur l'hôte montre la machine, le dossier et la commande ou l'opération :
/// l'utilisateur doit voir exactement ce qui va tourner sur sa machine.
pub fn approval_message(tool: &str, args: &Value) -> String {
    if crate::memory_tools::is_host_tool(tool) {
        return host_approval_message(tool, args);
    }
    let (_, label) = policy_key(tool, args);
    let action = match tool {
        "memory_write" => "enregistrer un souvenir".to_string(),
        "memory_forget" => "oublier un souvenir".to_string(),
        "routine_upsert" => "enregistrer une routine".to_string(),
        "routine_delete" => "supprimer une routine".to_string(),
        "routine_trigger" => "lancer une routine maintenant".to_string(),
        "trigger_deploy" => "lancer un déploiement".to_string(),
        "cancel_deployment" => "annuler un déploiement".to_string(),
        "upsert_env_var" => "modifier une variable d'environnement".to_string(),
        "create_project" => "créer une application".to_string(),
        "write_project_file" => "écrire un fichier".to_string(),
        "run_workdir_command" => "exécuter une commande".to_string(),
        "mcp_call_tool" => format!("appeler {label}"),
        "install_skill" => "installer un skill (contenu non fiable)".to_string(),
        "create_skill" => "créer un skill".to_string(),
        "edit_skill" => "modifier un skill".to_string(),
        "remove_skill" => "retirer un skill".to_string(),
        "mcp_install" => "installer un connecteur MCP".to_string(),
        _ => format!("exécuter {label}"),
    };
    format!(
        "L'assistant veut {action}. Approuve pour lancer l'action, ou refuse pour l'annuler."
    )
}

fn host_approval_message(tool: &str, args: &Value) -> String {
    let node = arg_str(args, &["node"]);
    let node = if node.is_empty() { "default" } else { node };
    let folder = host_folder(tool, args);
    let detail = match tool {
        "node_exec" => format!("Commande : {}", clip_arg(arg_str(args, &["command"]), 500)),
        "node_list_files" => format!("Opération : lister {}", arg_str(args, &["path"])),
        "node_read_file" => format!("Opération : lire {}", arg_str(args, &["path"])),
        "node_write_file" => {
            let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
            format!(
                "Opération : écrire {} ({} octets)",
                arg_str(args, &["path"]),
                content.len()
            )
        }
        "node_mkdir" => format!("Opération : créer le dossier {}", arg_str(args, &["path"])),
        "node_move" => format!(
            "Opération : déplacer {} vers {}",
            arg_str(args, &["from"]),
            arg_str(args, &["to"])
        ),
        "node_delete" => {
            let recursive = args.get("recursive").and_then(|v| v.as_bool()).unwrap_or(false);
            if recursive {
                format!(
                    "Opération : supprimer {} et son contenu",
                    arg_str(args, &["path"])
                )
            } else {
                format!("Opération : supprimer {}", arg_str(args, &["path"]))
            }
        }
        _ => format!("Opération : {tool}"),
    };
    format!(
        "L'assistant veut agir sur la machine « {node} ».\nDossier : {folder}\n{detail}\nApprouve pour lancer l'action, ou refuse pour l'annuler."
    )
}

fn host_folder(tool: &str, args: &Value) -> String {
    let raw = match tool {
        "node_exec" => arg_str(args, &["workdir"]),
        "node_move" => arg_str(args, &["from"]),
        _ => arg_str(args, &["path"]),
    };
    if raw.is_empty() {
        return "dossier autorisé par défaut".into();
    }
    if tool == "node_exec" || tool == "node_list_files" || tool == "node_mkdir" {
        return raw.to_string();
    }
    std::path::Path::new(raw)
        .parent()
        .and_then(|p| p.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(raw)
        .to_string()
}

fn clip_arg(value: &str, max: usize) -> String {
    let count = value.chars().count();
    if count <= max {
        value.to_string()
    } else {
        let clipped: String = value.chars().take(max).collect();
        format!("{clipped}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn local_reads_pass_and_writes_wait() {
        assert!(!requires_approval("memory_search", &json!({}), &[]));
        assert!(!requires_approval("routine_list", &json!({}), &[]));
        assert!(!requires_approval("web_search", &json!({"query": "TAD Tesla"}), &[]));
        assert!(!requires_approval("web_fetch", &json!({"url": "https://example.com"}), &[]));
        assert!(requires_approval("web_save", &json!({"url": "https://example.com"}), &[]));
        assert!(!requires_approval("run_python", &json!({"code": "1+1"}), &[]));
        assert!(!requires_approval(
            "routine_upsert",
            &json!({"name": "Veille", "prompt": "Dis s'il y a du nouveau.", "cron": "0 9 * * *"}),
            &[]
        ));
        assert!(!requires_approval("run_routine_now", &json!({"name": "Veille"}), &[]));
        assert!(requires_approval("memory_write", &json!({"content": "x"}), &[]));
        assert!(requires_approval("memory_forget", &json!({"uuid": "a"}), &[]));
        assert!(requires_approval("routine_delete", &json!({}), &[]));
        assert!(requires_approval("run_workdir_command", &json!({}), &[]));
        assert!(!requires_approval("list_deployments", &json!({}), &[]));
        assert!(!requires_approval("get_container_logs", &json!({}), &[]));
        assert!(!requires_approval("list_env_vars", &json!({}), &[]));
        assert!(requires_approval("trigger_deploy", &json!({}), &[]));
        assert!(requires_approval("upsert_env_var", &json!({}), &[]));
        assert!(requires_approval("create_project", &json!({}), &[]));
        assert!(requires_approval("write_project_file", &json!({}), &[]));
        assert!(!requires_approval("list_nodes", &json!({}), &[]));
        assert!(requires_approval("node_exec", &json!({"node": "default", "command": "ls"}), &[]));
        assert!(requires_approval("node_read_file", &json!({"node": "default", "path": "/tmp/a"}), &[]));
        assert!(requires_approval("node_delete", &json!({"node": "nas", "path": "/DATA/a"}), &[]));
    }

    #[test]
    fn host_approval_shows_machine_folder_and_command() {
        let msg = approval_message(
            "node_exec",
            &json!({"node": "NAS", "command": "uname -a", "workdir": "/DATA/AppData"}),
        );
        assert!(msg.contains("NAS"), "{msg}");
        assert!(msg.contains("/DATA/AppData"), "{msg}");
        assert!(msg.contains("uname -a"), "{msg}");
        let write = approval_message(
            "node_write_file",
            &json!({"node": "Demeter", "path": "/home/moi/note.txt", "content": "secret-contenu"}),
        );
        assert!(write.contains("Demeter"), "{write}");
        assert!(write.contains("/home/moi"), "{write}");
        assert!(write.contains("note.txt"), "{write}");
        assert!(!write.contains("secret-contenu"), "{write}");
    }

    #[test]
    fn mcp_classifies_remote_tool_names() {
        let del = json!({"server": "ha", "tool": "delete_entity"});
        let list = json!({"server_id": "zima", "tool_name": "list_containers"});
        let exec = json!({"server": "zima", "tool": "system.exec"});
        let unknown = json!({"server": "freefall", "tool": "widgetize"});
        assert!(requires_approval("mcp_call_tool", &del, &[]));
        assert!(!requires_approval("mcp_call_tool", &list, &[]));
        assert!(requires_approval("mcp_call_tool", &exec, &[]));
        assert!(requires_approval("mcp_call_tool", &unknown, &[]));
        assert!(remote_is_write("turn_on"));
        assert!(remote_is_read("get_state"));
        assert!(!remote_is_read("get_or_delete"));
    }

    #[test]
    fn user_override_wins() {
        let policies = vec![ToolPolicy {
            key: "ha:delete_entity".into(),
            requires_approval: false,
        }];
        let args = json!({"server": "ha", "tool": "delete_entity"});
        assert!(!requires_approval("mcp_call_tool", &args, &policies));
        let forced = vec![ToolPolicy {
            key: "local:memory_search".into(),
            requires_approval: true,
        }];
        assert!(requires_approval("memory_search", &json!({}), &forced));
        let blanket = vec![ToolPolicy {
            key: "local:mcp_call_tool".into(),
            requires_approval: false,
        }];
        assert!(!requires_approval(
            "mcp_call_tool",
            &json!({"server": "ha", "tool": "list_states"}),
            &blanket
        ));
        let both = vec![
            ToolPolicy {
                key: "local:mcp_call_tool".into(),
                requires_approval: false,
            },
            ToolPolicy {
                key: "ha:delete_entity".into(),
                requires_approval: true,
            },
        ];
        assert!(requires_approval(
            "mcp_call_tool",
            &json!({"server": "ha", "tool": "delete_entity"}),
            &both
        ));
    }

    #[test]
    fn approval_text_hides_argument_values() {
        let args = json!({"server": "ha", "tool": "send_message", "token": "super-secret-value"});
        let msg = approval_message("mcp_call_tool", &args);
        assert!(msg.contains("send_message"));
        assert!(msg.contains("Approuve"));
        assert!(!msg.contains("super-secret-value"));
    }
}
