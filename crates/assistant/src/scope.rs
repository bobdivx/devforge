//! Portée d'un bot : personnel libre, bot principal de la plateforme, ou bot d'une app.

use devforge_shared::ToolDefinition;
use serde_json::{json, Value};

use crate::memory_tools::{builtin_definitions, host_definitions};

/// Rôle d'un bot dans l'espace unifié.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotScope {
    /// Bot libre (veille, recettes…) : outils d'aujourd'hui.
    Personal,
    /// Bot principal épinglé : toutes les apps du compte.
    Platform,
    /// Bot rattaché à une app : contexte de cette app seulement.
    App,
}

impl BotScope {
    pub fn from_flags(is_default: bool, project_id: &str) -> Self {
        if is_default {
            Self::Platform
        } else if !project_id.trim().is_empty() {
            Self::App
        } else {
            Self::Personal
        }
    }
}

fn def(name: &str, description: &str, parameters: Value) -> ToolDefinition {
    ToolDefinition {
        name: name.into(),
        description: description.into(),
        parameters,
    }
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": props,
        "required": required,
        "additionalProperties": false,
    })
}

fn project_uuid_prop() -> Value {
    json!({"project_uuid": {"type": "string", "description": "Identifiant de l'application"}})
}

/// Outils de gestion d'apps, communs au bot principal et au bot d'une app.
pub fn app_ops_definitions(require_project: bool) -> Vec<ToolDefinition> {
    let req: &[&str] = if require_project { &["project_uuid"] } else { &[] };
    let mut project = project_uuid_prop();
    if let Some(map) = project.as_object_mut() {
        if !require_project {
            map.insert(
                "project_uuid".into(),
                json!({"type": "string", "description": "Omis : l'app de ce bot"}),
            );
        }
    }
    vec![
        def(
            "list_deployments",
            "Liste les déploiements d'une application (état, commit, date).",
            obj(project.clone(), req),
        ),
        def(
            "get_deployment_logs",
            "Lit les logs de build d'un déploiement.",
            obj(
                json!({
                    "project_uuid": project["project_uuid"].clone(),
                    "deployment_uuid": {"type": "string"}
                }),
                if require_project {
                    &["deployment_uuid"]
                } else {
                    &["deployment_uuid"]
                },
            ),
        ),
        def(
            "get_container_logs",
            "Lit les logs runtime du conteneur d'une application.",
            obj(project.clone(), req),
        ),
        def(
            "list_env_vars",
            "Liste les variables d'environnement (secrets masqués).",
            obj(project.clone(), req),
        ),
        def(
            "upsert_env_var",
            "Crée ou met à jour une variable d'environnement. Demande un accord.",
            obj(
                json!({
                    "project_uuid": project["project_uuid"].clone(),
                    "key": {"type": "string"},
                    "value": {"type": "string"},
                    "is_secret": {"type": "boolean"}
                }),
                if require_project {
                    &["project_uuid", "key", "value"]
                } else {
                    &["key", "value"]
                },
            ),
        ),
        def(
            "list_project_domains",
            "Liste les domaines d'une application.",
            obj(project.clone(), req),
        ),
        def(
            "trigger_deploy",
            "Lance un déploiement ou un redéploiement. Demande un accord.",
            obj(
                json!({
                    "project_uuid": project["project_uuid"].clone(),
                    "message": {"type": "string"}
                }),
                req,
            ),
        ),
        def(
            "cancel_deployment",
            "Annule un déploiement en cours. Demande un accord.",
            obj(
                json!({
                    "project_uuid": project["project_uuid"].clone(),
                    "deployment_uuid": {"type": "string"}
                }),
                &["deployment_uuid"],
            ),
        ),
        def(
            "http_smoke",
            "Vérifie qu'une URL d'application répond.",
            obj(
                json!({
                    "project_uuid": project["project_uuid"].clone(),
                    "url": {"type": "string"}
                }),
                &[],
            ),
        ),
    ]
}

/// Outils code / agents projet, pour le bot dédié d'une app.
pub fn app_code_definitions() -> Vec<ToolDefinition> {
    let project = json!({"project_uuid": {"type": "string", "description": "Omis : l'app de ce bot"}});
    vec![
        def(
            "list_project_files",
            "Liste les fichiers du dépôt de travail de l'app.",
            obj(json!({"project_uuid": project.clone()}), &[]),
        ),
        def(
            "read_project_file",
            "Lit un fichier du dépôt de travail.",
            obj(
                json!({"project_uuid": project.clone(), "path": {"type": "string"}}),
                &["path"],
            ),
        ),
        def(
            "write_project_file",
            "Écrit un fichier dans le brouillon local. Demande un accord.",
            obj(
                json!({
                    "project_uuid": project.clone(),
                    "path": {"type": "string"},
                    "content": {"type": "string"}
                }),
                &["path", "content"],
            ),
        ),
        def(
            "read_github_file",
            "Lit un fichier sur GitHub.",
            obj(
                json!({"project_uuid": project.clone(), "path": {"type": "string"}}),
                &["path"],
            ),
        ),
        def(
            "github_list_prs",
            "Liste les pull requests du dépôt de l'app.",
            obj(json!({"project_uuid": project.clone()}), &[]),
        ),
        def(
            "start_local_preview",
            "Démarre l'aperçu local du brouillon.",
            obj(json!({"project_uuid": project.clone()}), &[]),
        ),
        def(
            "stop_local_preview",
            "Arrête l'aperçu local.",
            obj(json!({"project_uuid": project.clone()}), &[]),
        ),
        def(
            "local_preview_status",
            "État de l'aperçu local.",
            obj(json!({"project_uuid": project.clone()}), &[]),
        ),
        def(
            "run_workdir_command",
            "Exécute une commande dans le dossier de travail. Demande un accord.",
            obj(
                json!({"project_uuid": project.clone(), "command": {"type": "string"}}),
                &["command"],
            ),
        ),
        def(
            "list_project_agents",
            "Liste les agents rattachés à l'app.",
            obj(json!({"project_uuid": project.clone()}), &[]),
        ),
        def(
            "create_project_agent",
            "Crée un agent sur l'app. Demande un accord.",
            obj(
                json!({
                    "project_uuid": project.clone(),
                    "name": {"type": "string"},
                    "kind": {"type": "string"}
                }),
                &["name"],
            ),
        ),
        def(
            "list_agent_messages",
            "Lit l'historique d'un agent de l'app.",
            obj(
                json!({
                    "project_uuid": project.clone(),
                    "agent_uuid": {"type": "string"}
                }),
                &["agent_uuid"],
            ),
        ),
        def(
            "run_application_tests",
            "Lance les tests de l'application.",
            obj(json!({"project_uuid": project.clone()}), &[]),
        ),
        def(
            "review_project_security",
            "Passe en revue la sécurité de l'app.",
            obj(json!({"project_uuid": project.clone()}), &[]),
        ),
        def(
            "web_save",
            "Télécharge une page publique et ses CSS, JS et images dans le dossier de travail de l'app. Demande un accord.",
            obj(
                json!({
                    "project_uuid": project,
                    "url": {"type": "string"},
                    "path": {"type": "string"},
                    "include_assets": {"type": "boolean"}
                }),
                &["url"],
            ),
        ),
    ]
}

/// Outils du bot principal pour créer et voir le parc d'apps.
pub fn platform_definitions() -> Vec<ToolDefinition> {
    let mut tools = builtin_definitions();
    tools.extend(host_definitions());
    tools.extend(app_ops_definitions(true));
    tools.push(def(
        "create_project",
        "Crée une application vide dans l'espace du compte. Demande un accord.",
        obj(
            json!({
                "name": {"type": "string"},
                "git_repository": {"type": "string"},
                "git_branch": {"type": "string"}
            }),
            &["name"],
        ),
    ));
    tools
}

/// Outils du bot dédié : socle personnel + contexte complet de l'app.
pub fn app_bot_definitions() -> Vec<ToolDefinition> {
    let mut tools = builtin_definitions();
    tools.extend(app_ops_definitions(false));
    tools.extend(app_code_definitions());
    tools
}

/// Schémas présentés au modèle selon le rôle du bot.
pub fn definitions_for(scope: BotScope) -> Vec<ToolDefinition> {
    match scope {
        BotScope::Personal => {
            let mut tools = builtin_definitions();
            tools.extend(host_definitions());
            tools
        }
        BotScope::Platform => platform_definitions(),
        BotScope::App => app_bot_definitions(),
    }
}

/// Noms d'outils projet servis par le registre agent (hors outils déjà dans l'assistant).
pub fn registry_tool_names(scope: BotScope) -> &'static [&'static str] {
    match scope {
        BotScope::Personal => &[],
        BotScope::Platform => &[
            "list_deployments",
            "get_deployment_logs",
            "get_container_logs",
            "list_env_vars",
            "upsert_env_var",
            "trigger_deploy",
            "cancel_deployment",
            "http_smoke",
        ],
        BotScope::App => &[
            "list_deployments",
            "get_deployment_logs",
            "get_container_logs",
            "list_env_vars",
            "upsert_env_var",
            "trigger_deploy",
            "cancel_deployment",
            "http_smoke",
            "list_project_files",
            "read_project_file",
            "write_project_file",
            "read_github_file",
            "github_list_prs",
            "start_local_preview",
            "stop_local_preview",
            "local_preview_status",
            "run_workdir_command",
            "list_project_agents",
            "create_project_agent",
            "list_agent_messages",
            "run_application_tests",
            "review_project_security",
            "web_save",
        ],
    }
}

pub fn is_scoped_tool(scope: BotScope, name: &str) -> bool {
    registry_tool_names(scope).contains(&name)
        || matches!(
            (scope, name),
            (BotScope::Platform, "create_project" | "list_project_domains")
                | (BotScope::App, "list_project_domains")
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_bots_keep_the_current_tool_set() {
        let names: Vec<_> = definitions_for(BotScope::Personal)
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert!(names.contains(&"list_projects".into()));
        assert!(names.contains(&"run_python".into()));
        assert!(names.contains(&"web_search".into()));
        assert!(names.contains(&"web_fetch".into()));
        assert!(names.contains(&"node_exec".into()));
        assert!(names.contains(&"node_write_file".into()));
        assert!(!names.contains(&"trigger_deploy".into()));
        assert!(!names.contains(&"write_project_file".into()));
        assert!(!names.contains(&"web_save".into()));
    }

    #[test]
    fn platform_bot_can_manage_apps_and_deployments() {
        let names: Vec<_> = definitions_for(BotScope::Platform)
            .into_iter()
            .map(|t| t.name)
            .collect();
        for need in [
            "list_projects",
            "get_project",
            "list_deployments",
            "get_deployment_logs",
            "get_container_logs",
            "list_env_vars",
            "upsert_env_var",
            "list_project_domains",
            "trigger_deploy",
            "create_project",
            "mcp_list_servers",
            "run_python",
            "routine_list",
            "memory_search",
            "web_search",
            "web_fetch",
            "node_exec",
            "node_write_file",
        ] {
            assert!(names.iter().any(|n| n == need), "manque {need}");
        }
        assert!(!names.iter().any(|n| n == "write_project_file"));
        assert!(!names.iter().any(|n| n == "web_save"));
    }

    #[test]
    fn app_bot_gets_project_and_code_tools() {
        let names: Vec<_> = definitions_for(BotScope::App)
            .into_iter()
            .map(|t| t.name)
            .collect();
        for need in [
            "get_project",
            "list_deployments",
            "get_container_logs",
            "list_project_files",
            "read_project_file",
            "write_project_file",
            "list_project_agents",
            "run_python",
            "memory_search",
            "web_search",
            "web_fetch",
            "web_save",
        ] {
            assert!(names.iter().any(|n| n == need), "manque {need}");
        }
        assert!(names.iter().any(|n| n == "list_project_files"));
        assert!(!names.iter().any(|n| n == "create_project"));
        assert!(!names.iter().any(|n| n == "node_exec"));
        assert!(!names.iter().any(|n| n == "node_write_file"));
        assert!(!names.iter().any(|n| n == "node_delete"));
    }

    #[test]
    fn scope_flags_pick_the_right_role() {
        assert_eq!(BotScope::from_flags(true, ""), BotScope::Platform);
        assert_eq!(BotScope::from_flags(true, "p1"), BotScope::Platform);
        assert_eq!(BotScope::from_flags(false, "p1"), BotScope::App);
        assert_eq!(BotScope::from_flags(false, ""), BotScope::Personal);
    }
}
