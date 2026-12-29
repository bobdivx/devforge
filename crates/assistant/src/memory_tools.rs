//! Outils mémoire de l'assistant : recherche, écriture, oubli. Le filtre de secrets du
//! store refuse les jetons avant qu'ils n'entrent dans la base.

use devforge_memory::{ForgetTarget, MemoryStore, Scope, SearchReq, Tier, WriteReq};
use devforge_shared::ToolDefinition;
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinTool {
    MemorySearch,
    MemoryWrite,
    MemoryForget,
    ListProjects,
    GetProject,
    McpListServers,
    McpListTools,
    McpCallTool,
    RoutineList,
    RoutineRuns,
    RoutineUpsert,
    RoutineDelete,
    RoutineTrigger,
    RunRoutineNow,
    WebSearch,
    WebFetch,
    RunPython,
    ListNodes,
    NodeExec,
    NodeListFiles,
    NodeReadFile,
    NodeWriteFile,
    NodeMkdir,
    NodeMove,
    NodeDelete,
}

impl BuiltinTool {
    pub fn name(self) -> &'static str {
        match self {
            BuiltinTool::MemorySearch => "memory_search",
            BuiltinTool::MemoryWrite => "memory_write",
            BuiltinTool::MemoryForget => "memory_forget",
            BuiltinTool::ListProjects => "list_projects",
            BuiltinTool::GetProject => "get_project",
            BuiltinTool::McpListServers => "mcp_list_servers",
            BuiltinTool::McpListTools => "mcp_list_tools",
            BuiltinTool::McpCallTool => "mcp_call_tool",
            BuiltinTool::RoutineList => "routine_list",
            BuiltinTool::RoutineRuns => "routine_runs",
            BuiltinTool::RoutineUpsert => "routine_upsert",
            BuiltinTool::RoutineDelete => "routine_delete",
            BuiltinTool::RoutineTrigger => "routine_trigger",
            BuiltinTool::RunRoutineNow => "run_routine_now",
            BuiltinTool::WebSearch => "web_search",
            BuiltinTool::WebFetch => "web_fetch",
            BuiltinTool::RunPython => "run_python",
            BuiltinTool::ListNodes => "list_nodes",
            BuiltinTool::NodeExec => "node_exec",
            BuiltinTool::NodeListFiles => "node_list_files",
            BuiltinTool::NodeReadFile => "node_read_file",
            BuiltinTool::NodeWriteFile => "node_write_file",
            BuiltinTool::NodeMkdir => "node_mkdir",
            BuiltinTool::NodeMove => "node_move",
            BuiltinTool::NodeDelete => "node_delete",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "memory_search" => BuiltinTool::MemorySearch,
            "memory_write" => BuiltinTool::MemoryWrite,
            "memory_forget" => BuiltinTool::MemoryForget,
            "list_projects" => BuiltinTool::ListProjects,
            "get_project" => BuiltinTool::GetProject,
            "mcp_list_servers" => BuiltinTool::McpListServers,
            "mcp_list_tools" => BuiltinTool::McpListTools,
            "mcp_call_tool" => BuiltinTool::McpCallTool,
            "routine_list" => BuiltinTool::RoutineList,
            "routine_runs" => BuiltinTool::RoutineRuns,
            "routine_upsert" => BuiltinTool::RoutineUpsert,
            "routine_delete" => BuiltinTool::RoutineDelete,
            "routine_trigger" => BuiltinTool::RoutineTrigger,
            "run_routine_now" => BuiltinTool::RunRoutineNow,
            "web_search" => BuiltinTool::WebSearch,
            "web_fetch" => BuiltinTool::WebFetch,
            "run_python" => BuiltinTool::RunPython,
            "list_nodes" => BuiltinTool::ListNodes,
            "node_exec" => BuiltinTool::NodeExec,
            "node_list_files" => BuiltinTool::NodeListFiles,
            "node_read_file" => BuiltinTool::NodeReadFile,
            "node_write_file" => BuiltinTool::NodeWriteFile,
            "node_mkdir" => BuiltinTool::NodeMkdir,
            "node_move" => BuiltinTool::NodeMove,
            "node_delete" => BuiltinTool::NodeDelete,
            _ => return None,
        })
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

/// Schémas présentés au modèle. Les descriptions sont en français.
pub fn builtin_definitions() -> Vec<ToolDefinition> {
    vec![
        def(
            "memory_search",
            "Cherche dans ce que tu sais déjà de l'utilisateur (faits, préférences, notes).",
            obj(json!({"query": {"type": "string"}, "project_uuid": {"type": "string"}}), &["query"]),
        ),
        def(
            "memory_write",
            "Enregistre un fait ou une préférence durable. Demande un accord. N'y mets jamais de secret.",
            obj(
                json!({
                    "content": {"type": "string"},
                    "kind": {"type": "string", "description": "fact, preference, decision, todo, context"},
                    "scope": {"type": "string", "description": "user ou project"},
                    "project_uuid": {"type": "string"},
                    "tier": {"type": "string", "description": "profile, note ou log"}
                }),
                &["content"],
            ),
        ),
        def(
            "memory_forget",
            "Oublie un souvenir par son identifiant. Demande un accord.",
            obj(json!({"uuid": {"type": "string"}}), &["uuid"]),
        ),
        def(
            "list_projects",
            "Liste les applications du compte (nom, état, adresse publique).",
            obj(json!({}), &[]),
        ),
        def(
            "get_project",
            "Détail public d'une application.",
            obj(json!({"project_uuid": {"type": "string"}}), &["project_uuid"]),
        ),
        def(
            "mcp_list_servers",
            "Liste les serveurs MCP configurés (sans secrets).",
            obj(json!({}), &[]),
        ),
        def(
            "mcp_list_tools",
            "Découvre les outils d'un serveur MCP.",
            obj(json!({"server": {"type": "string"}}), &["server"]),
        ),
        def(
            "mcp_call_tool",
            "Appelle un outil d'un serveur MCP. Les écritures, suppressions, commandes et envois attendent un accord.",
            obj(
                json!({
                    "server": {"type": "string"},
                    "tool": {"type": "string"},
                    "arguments": {"type": "object"}
                }),
                &["server", "tool"],
            ),
        ),
        def(
            "routine_list",
            "Liste les routines de l'utilisateur (horaire, état, dernier résumé, dernière erreur, prochaine exécution).",
            obj(json!({}), &[]),
        ),
        def(
            "routine_runs",
            "Historique récent d'une routine.",
            obj(json!({"routine_id": {"type": "string"}}), &["routine_id"]),
        ),
        def(
            "routine_upsert",
            "Crée ou met à jour une veille. Part tout de suite : c'est réversible. cron : 5 champs, au moins 5 minutes. timezone : Europe/Paris si absent. Le prompt dit quoi vérifier et de ne prévenir que s'il y a du nouveau.",
            obj(
                json!({
                    "id": {"type": "string"},
                    "name": {"type": "string"},
                    "prompt": {"type": "string"},
                    "cron": {"type": "string"},
                    "timezone": {"type": "string"}
                }),
                &["name", "prompt", "cron"],
            ),
        ),
        def(
            "routine_delete",
            "Supprime une routine. Demande un accord.",
            obj(json!({"routine_id": {"type": "string"}}), &["routine_id"]),
        ),
        def(
            "routine_trigger",
            "Lance une routine tout de suite. Demande un accord.",
            obj(json!({"routine_id": {"type": "string"}}), &["routine_id"]),
        ),
        def(
            "run_routine_now",
            "Lance une veille tout de suite, sans attendre l'horaire. À utiliser quand l'utilisateur demande de la lancer maintenant, ou pourquoi elle n'a pas tourné. routine_id ou name.",
            obj(
                json!({
                    "routine_id": {"type": "string"},
                    "name": {"type": "string", "description": "Nom de la veille si l'identifiant est inconnu"}
                }),
                &[],
            ),
        ),
        def(
            "web_search",
            "Cherche sur le web public. À utiliser dès qu'un sujet, un sigle ou une actu n'est pas déjà connu.",
            obj(json!({"query": {"type": "string"}}), &["query"]),
        ),
        def(
            "web_fetch",
            "Ouvre une page http(s) publique : texte, HTML source, et liste des CSS, JS et images liés. Si la page dépend de JavaScript, un navigateur isolé la rend quand il est disponible ; sinon le HTML initial est renvoyé avec un message clair. Pour enregistrer dans une app, le bot dédié utilise web_save.",
            obj(
                json!({
                    "url": {"type": "string"},
                    "include_html": {"type": "boolean"},
                    "include_assets": {"type": "boolean"},
                    "render": {"type": "boolean"}
                }),
                &["url"],
            ),
        ),
        def(
            "run_python",
            "Exécute un court extrait Python pur dans un bac à sable (calculs exacts, tri, dates, JSON, texte, logique). Pas de paquets pip, pas de fichiers, pas de réseau, pas de variables d'environnement. `print(...)` est renvoyé dans stdout. `inputs` injecte des variables nommées. Limites : 2 s, 16 Mio, sortie 16 Kio.",
            obj(
                json!({
                    "code": {"type": "string", "description": "Code Python à exécuter"},
                    "inputs": {"type": "object", "description": "Variables nommées injectées dans le script"}
                }),
                &["code"],
            ),
        ),
        def(
            "list_nodes",
            "Liste les machines connectées à DevForge (PC, NAS, serveurs : identifiant, nom, rôle, OS, état en ligne/hors ligne).",
            obj(json!({}), &[]),
        ),
    ]
}

/// Outils d'accès à la machine réelle. Réservés aux bots personnels et au bot principal.
pub fn host_definitions() -> Vec<ToolDefinition> {
    let node = json!({"type": "string", "description": "Identifiant ou nom de la machine (list_nodes, ou \"default\")"});
    let path = json!({"type": "string", "description": "Chemin absolu dans un dossier autorisé de cette machine"});
    vec![
        def(
            "node_exec",
            "Exécute une commande ou un script sur la machine réelle (hors conteneur Docker et hors Flatpak), dans un dossier autorisé. Demande un accord.",
            obj(
                json!({
                    "node": node.clone(),
                    "command": {"type": "string", "description": "Commande shell à exécuter sur l'hôte"},
                    "workdir": {"type": "string", "description": "Dossier de travail absolu, dans les dossiers autorisés"},
                    "timeout_secs": {"type": "integer", "description": "Délai max en secondes (défaut 30, max 120)"}
                }),
                &["node", "command"],
            ),
        ),
        def(
            "node_list_files",
            "Liste un dossier de la machine réelle. Demande un accord.",
            obj(json!({"node": node.clone(), "path": path.clone()}), &["node", "path"]),
        ),
        def(
            "node_read_file",
            "Lit un fichier texte de la machine réelle. Demande un accord.",
            obj(json!({"node": node.clone(), "path": path.clone()}), &["node", "path"]),
        ),
        def(
            "node_write_file",
            "Écrit ou crée un fichier sur la machine réelle. Demande un accord.",
            obj(
                json!({"node": node.clone(), "path": path.clone(), "content": {"type": "string"}}),
                &["node", "path", "content"],
            ),
        ),
        def(
            "node_mkdir",
            "Crée un dossier sur la machine réelle. Demande un accord.",
            obj(json!({"node": node.clone(), "path": path.clone()}), &["node", "path"]),
        ),
        def(
            "node_move",
            "Déplace ou renomme un fichier ou un dossier sur la machine réelle. Demande un accord.",
            obj(
                json!({"node": node.clone(), "from": path.clone(), "to": path.clone()}),
                &["node", "from", "to"],
            ),
        ),
        def(
            "node_delete",
            "Supprime un fichier, ou un dossier vide, sur la machine réelle. recursive=true supprime un dossier et son contenu. Demande un accord.",
            obj(
                json!({
                    "node": node,
                    "path": path,
                    "recursive": {"type": "boolean", "description": "Supprimer un dossier non vide"}
                }),
                &["node", "path"],
            ),
        ),
    ]
}

/// Vrai pour une commande ou une opération de fichier sur l'hôte.
pub fn is_host_tool(name: &str) -> bool {
    matches!(
        name,
        "node_exec"
            | "node_list_files"
            | "node_read_file"
            | "node_write_file"
            | "node_mkdir"
            | "node_move"
            | "node_delete"
    )
}

fn str_arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(|v| v.as_str()).unwrap_or("").trim()
}

/// Exécute un outil mémoire. `None` si le nom n'est pas un outil mémoire.
pub async fn dispatch_memory(
    store: &dyn MemoryStore,
    user: &str,
    name: &str,
    args: &Value,
) -> Option<Value> {
    dispatch_memory_scoped(store, user, None, name, args).await
}

/// Comme [`dispatch_memory`], en rattachant lectures et écritures au bot.
/// Les souvenirs déjà en portée utilisateur restent lisibles : rien n'est perdu.
pub async fn dispatch_memory_scoped(
    store: &dyn MemoryStore,
    user: &str,
    bot_id: Option<&str>,
    name: &str,
    args: &Value,
) -> Option<Value> {
    let bot = bot_id.map(str::trim).filter(|s| !s.is_empty());
    match name {
        "memory_search" => Some(search(store, user, bot, args).await),
        "memory_write" => Some(write(store, user, bot, args).await),
        "memory_forget" => Some(forget(store, user, args).await),
        _ => None,
    }
}

async fn search(store: &dyn MemoryStore, user: &str, bot_id: Option<&str>, args: &Value) -> Value {
    let query = str_arg(args, "query");
    if query.is_empty() {
        return json!({"ok": false, "error": "Indique quoi chercher."});
    }
    let mut req = SearchReq::new(query);
    req.limit = 8;
    if let Some(pid) = args.get("project_uuid").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        req.scopes = vec![Scope::User, Scope::Project(pid.to_string())];
    } else {
        req.scopes = vec![Scope::User];
    }
    if let Some(bot) = bot_id {
        req.scopes.push(Scope::Agent(bot.to_string()));
    }
    match store.search(user, &req).await {
        Ok(items) => json!({
            "ok": true,
            "items": items.iter().map(|it| json!({
                "uuid": it.uuid,
                "content": it.content,
                "kind": it.kind,
                "tier": it.tier.as_str(),
                "scope": it.scope.name(),
            })).collect::<Vec<_>>()
        }),
        Err(e) => json!({"ok": false, "error": e.to_string()}),
    }
}

async fn write(store: &dyn MemoryStore, user: &str, bot_id: Option<&str>, args: &Value) -> Value {
    let content = str_arg(args, "content");
    if content.is_empty() {
        return json!({"ok": false, "error": "Le souvenir est vide."});
    }
    let scope = match str_arg(args, "scope") {
        "project" => {
            let pid = str_arg(args, "project_uuid");
            if pid.is_empty() {
                return json!({"ok": false, "error": "La portée projet demande un project_uuid."});
            }
            Scope::Project(pid.to_string())
        }
        _ => match bot_id {
            Some(bot) => Scope::Agent(bot.to_string()),
            None => Scope::User,
        },
    };
    let tier = Tier::parse(str_arg(args, "tier")).unwrap_or(Tier::Note);
    let kind = {
        let k = str_arg(args, "kind");
        if k.is_empty() { "fact" } else { k }
    };
    if !devforge_memory::KINDS.contains(&kind) && kind != "fact" {
        return json!({"ok": false, "error": "Type de souvenir inconnu."});
    }
    let mut req = WriteReq::new(user, scope, tier, kind, content);
    req.source = "user_said".into();
    req.created_by = "assistant".into();
    match store.write(req).await {
        Ok(outcome) => json!({
            "ok": outcome.label() != "rejected",
            "outcome": outcome.label(),
            "uuid": outcome.uuid(),
            "error": match &outcome {
                devforge_memory::WriteOutcome::Rejected(m) => Some(m.clone()),
                _ => None,
            },
        }),
        Err(e) => json!({"ok": false, "error": e.to_string()}),
    }
}

async fn forget(store: &dyn MemoryStore, user: &str, args: &Value) -> Value {
    let uuid = str_arg(args, "uuid");
    if uuid.is_empty() {
        return json!({"ok": false, "error": "Indique l'identifiant du souvenir."});
    }
    match store.forget(user, ForgetTarget::Uuid(uuid.to_string()), Some("assistant".into())).await {
        Ok(0) => json!({"ok": false, "error": "Souvenir introuvable."}),
        Ok(n) => json!({"ok": true, "forgotten": n}),
        Err(e) => json!({"ok": false, "error": e.to_string()}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devforge_memory::InMemoryStore;

    #[tokio::test]
    async fn crud_and_secret_rejection() {
        let store = InMemoryStore::new();
        let user = "user-1";
        let wrote = dispatch_memory(
            &store,
            user,
            "memory_write",
            &json!({"content": "Préfère les réponses courtes", "kind": "preference", "tier": "profile"}),
        )
        .await
        .unwrap();
        assert_eq!(wrote["ok"], true);
        let uuid = wrote["uuid"].as_str().unwrap();

        let found = dispatch_memory(
            &store,
            user,
            "memory_search",
            &json!({"query": "réponses courtes"}),
        )
        .await
        .unwrap();
        assert_eq!(found["ok"], true);
        assert_eq!(found["items"][0]["uuid"], uuid);

        let secret = dispatch_memory(
            &store,
            user,
            "memory_write",
            &json!({"content": "clé sk-abcdefghijklmnopqrstuvwxyz123456"}),
        )
        .await
        .unwrap();
        assert_eq!(secret["ok"], false);
        assert_eq!(secret["outcome"], "rejected");

        let still = dispatch_memory(&store, user, "memory_search", &json!({"query": "sk-abcdefghijklmnopqrstuvwxyz123456"})).await.unwrap();
        let items = still["items"].as_array().cloned().unwrap_or_default();
        assert!(items.iter().all(|it| !it["content"].as_str().unwrap_or("").contains("sk-")));

        let forgotten = dispatch_memory(&store, user, "memory_forget", &json!({"uuid": uuid})).await.unwrap();
        assert_eq!(forgotten["ok"], true);
        let after = dispatch_memory(&store, user, "memory_search", &json!({"query": "réponses"})).await.unwrap();
        assert!(after["items"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_bot_keeps_its_own_memories() {
        let store = InMemoryStore::new();
        let wrote = dispatch_memory_scoped(
            &store,
            "user-1",
            Some("bot-a"),
            "memory_write",
            &json!({"content": "Le bot aime le thé", "kind": "preference", "tier": "profile"}),
        )
        .await
        .unwrap();
        assert_eq!(wrote["ok"], true);
        let mine = dispatch_memory_scoped(
            &store,
            "user-1",
            Some("bot-a"),
            "memory_search",
            &json!({"query": "thé"}),
        )
        .await
        .unwrap();
        assert_eq!(mine["items"].as_array().unwrap().len(), 1);
        let other = dispatch_memory_scoped(
            &store,
            "user-1",
            Some("bot-b"),
            "memory_search",
            &json!({"query": "thé"}),
        )
        .await
        .unwrap();
        assert!(other["items"].as_array().unwrap().is_empty());
    }

    #[test]
    fn definitions_cover_the_builtin_set() {
        let names: Vec<_> = builtin_definitions().into_iter().map(|d| d.name).collect();
        for tool in [
            BuiltinTool::MemorySearch,
            BuiltinTool::McpCallTool,
            BuiltinTool::RoutineTrigger,
            BuiltinTool::RunRoutineNow,
            BuiltinTool::RunPython,
        ] {
            assert!(names.iter().any(|n| n == tool.name()));
        }
    }
}
