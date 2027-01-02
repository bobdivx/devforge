//! Outils apps / déploiements / code pour le bot principal et les bots d'app.
//!
//! On réutilise le registre agent déjà exposé par l'API MCP DevForge.
//! L'identité (workspace) vient toujours de la session, jamais des arguments.

use devforge_assistant::{definitions_for, is_scoped_tool, BotScope};
use devforge_shared::ToolDefinition;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::assistant::{self, Identity};
use crate::routes::ApiError;
use crate::state::AppState;

#[derive(Debug, Clone)]
pub struct BotScopeRow {
    pub is_default: bool,
    pub project_id: String,
    pub project_name: String,
    pub scope: BotScope,
}

pub fn definitions(scope: BotScope) -> Vec<ToolDefinition> {
    let mut tools = definitions_for(scope);
    tools.extend(crate::assistant_skills::definitions());
    tools.extend(crate::assistant_mcp_install::definitions());
    tools
}

pub async fn load_scope(state: &AppState, user: &str, bot_id: &str) -> BotScopeRow {
    if bot_id.trim().is_empty() {
        return BotScopeRow {
            is_default: false,
            project_id: String::new(),
            project_name: String::new(),
            scope: BotScope::Personal,
        };
    }
    let row: Option<(bool, String, String)> = sqlx::query_as(
        r#"SELECT b.is_default, COALESCE(b.project_id, ''), COALESCE(p.name, '')
           FROM assistant_bots b
           LEFT JOIN projects p ON p.uuid = b.project_id
           WHERE b.id = $1 AND b.user_uuid = $2"#,
    )
    .bind(bot_id)
    .bind(user)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten();
    let (is_default, project_id, project_name) = row.unwrap_or((false, String::new(), String::new()));
    BotScopeRow {
        scope: BotScope::from_flags(is_default, &project_id),
        is_default,
        project_id,
        project_name,
    }
}

fn arg(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

pub fn split_github_repo(raw: &str) -> Option<(String, String)> {
    let mut s = raw.trim().trim_end_matches('/').trim_end_matches(".git");
    if let Some(rest) = s.strip_prefix("git@github.com:") {
        s = rest;
    } else if let Some(idx) = s.find("github.com/") {
        s = &s[idx + "github.com/".len()..];
    }
    let mut parts = s.split('/').filter(|p| !p.is_empty());
    let owner = parts.next()?.to_string();
    let repo = parts.next()?.to_string();
    if owner.is_empty() || repo.is_empty() {
        None
    } else {
        Some((owner, repo))
    }
}

async fn project_in_workspace(
    state: &AppState,
    workspace: &str,
    uuid: &str,
) -> Result<(String, String, String, String), String> {
    let row: Option<(String, String, String, String)> = sqlx::query_as(
        r#"SELECT uuid, name, COALESCE(git_repository, ''), COALESCE(production_url, '')
           FROM projects WHERE uuid = $1 AND workspace_uuid = $2"#,
    )
    .bind(uuid)
    .bind(workspace)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    row.ok_or_else(|| "Application introuvable.".into())
}

async fn resolve_project_uuid(
    state: &AppState,
    workspace: &str,
    scope: &BotScopeRow,
    args: &Value,
) -> Result<String, String> {
    let asked = {
        let a = arg(args, "project_uuid");
        if a.is_empty() {
            arg(args, "project")
        } else {
            a
        }
    };
    let uuid = if !asked.is_empty() {
        asked
    } else if !scope.project_id.is_empty() {
        scope.project_id.clone()
    } else {
        return Err("Indique l'application.".into());
    };
    if scope.scope == BotScope::App && uuid != scope.project_id {
        let same_group: Option<(i32,)> = sqlx::query_as(
            r#"SELECT 1
               FROM app_group_members a
               JOIN app_group_members b ON a.group_uuid = b.group_uuid
               WHERE a.project_uuid = $1 AND b.project_uuid = $2
               LIMIT 1"#,
        )
        .bind(&scope.project_id)
        .bind(&uuid)
        .fetch_optional(&state.pool)
        .await
        .ok()
        .flatten();
        if same_group.is_none() {
            return Err("Ce bot ne gère que son application (et celles du même groupe).".into());
        }
    }
    project_in_workspace(state, workspace, &uuid).await?;
    Ok(uuid)
}

async fn deployment_in_workspace(
    state: &AppState,
    workspace: &str,
    deployment_uuid: &str,
    expected_project: Option<&str>,
) -> Result<String, String> {
    let row: Option<(String,)> = sqlx::query_as(
        r#"SELECT p.uuid FROM deployments d
           JOIN projects p ON p.id = d.project_id
           WHERE d.uuid = $1 AND p.workspace_uuid = $2"#,
    )
    .bind(deployment_uuid)
    .bind(workspace)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    let Some((project,)) = row else {
        return Err("Déploiement introuvable.".into());
    };
    if let Some(want) = expected_project {
        if project != want {
            return Err("Ce déploiement n'appartient pas à cette app.".into());
        }
    }
    Ok(project)
}

fn inject_project(mut args: Value, project_uuid: &str) -> Value {
    if let Some(obj) = args.as_object_mut() {
        obj.insert("project_uuid".into(), json!(project_uuid));
        obj.insert("project".into(), json!(project_uuid));
        if obj.get("is_secret").is_some() && obj.get("secret").is_none() {
            obj.insert("secret".into(), obj["is_secret"].clone());
        }
    }
    args
}

async fn fill_github(state: &AppState, workspace: &str, project_uuid: &str, args: &mut Value) {
    if !arg(args, "owner").is_empty() && !arg(args, "repo").is_empty() {
        return;
    }
    if let Ok((_, _, git, _)) = project_in_workspace(state, workspace, project_uuid).await {
        if let Some((owner, repo)) = split_github_repo(&git) {
            if let Some(obj) = args.as_object_mut() {
                obj.entry("owner").or_insert(json!(owner));
                obj.entry("repo").or_insert(json!(repo));
            }
        }
    }
}

async fn fill_smoke_url(state: &AppState, workspace: &str, project_uuid: &str, args: &mut Value) {
    if !arg(args, "url").is_empty() {
        return;
    }
    if let Ok((_, _, _, url)) = project_in_workspace(state, workspace, project_uuid).await {
        if !url.is_empty() {
            if let Some(obj) = args.as_object_mut() {
                obj.insert("url".into(), json!(url));
            }
        }
    }
}

pub async fn list_project_domains(
    state: &AppState,
    workspace: &str,
    scope: &BotScopeRow,
    args: &Value,
) -> Result<Value, String> {
    let uuid = resolve_project_uuid(state, workspace, scope, args).await?;
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT id, fqdn, status FROM project_domains WHERE project_uuid = $1 ORDER BY fqdn",
    )
    .bind(&uuid)
    .fetch_all(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(json!({
        "ok": true,
        "project_uuid": uuid,
        "domains": rows.into_iter().map(|(id, fqdn, status)| json!({
            "id": id, "fqdn": fqdn, "status": status
        })).collect::<Vec<_>>(),
    }))
}

fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "app".into()
    } else {
        trimmed.chars().take(40).collect()
    }
}

pub async fn create_project(state: &AppState, workspace: &str, args: &Value) -> Result<Value, String> {
    let name = arg(args, "name");
    if name.is_empty() {
        return Ok(json!({"ok": false, "error": "Indique le nom de l'application."}));
    }
    let uuid = Uuid::new_v4().to_string();
    let mut slug = slugify(&name);
    let exists: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM projects WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
    if exists.0 > 0 {
        slug = format!("{slug}-{}", &uuid[..8]);
    }
    let now = chrono::Utc::now().to_rfc3339();
    let git = arg(args, "git_repository");
    let branch = {
        let b = arg(args, "git_branch");
        if b.is_empty() {
            "main".into()
        } else {
            b
        }
    };
    sqlx::query(
        r#"INSERT INTO projects
           (uuid, name, slug, status, git_repository, git_branch, workspace_uuid, created_at, updated_at)
           VALUES ($1, $2, $3, 'ready', $4, $5, $6, $7, $7)"#,
    )
    .bind(&uuid)
    .bind(&name)
    .bind(&slug)
    .bind(if git.is_empty() { None } else { Some(git.as_str()) })
    .bind(&branch)
    .bind(workspace)
    .bind(&now)
    .execute(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(json!({
        "ok": true,
        "uuid": uuid,
        "name": name,
        "slug": slug,
        "status": "ready",
        "git_repository": git,
        "git_branch": branch,
    }))
}

/// Exécute un outil de portée app / plateforme. `None` si ce n'est pas un de ces outils.
pub async fn dispatch(
    state: &AppState,
    workspace: &str,
    scope: &BotScopeRow,
    name: &str,
    args: Value,
) -> Option<Value> {
    if scope.scope == BotScope::Personal {
        return None;
    }
    if name == "list_project_domains" {
        return Some(
            list_project_domains(state, workspace, scope, &args)
                .await
                .unwrap_or_else(|e| json!({"ok": false, "error": e})),
        );
    }
    if name == "create_project" {
        if scope.scope != BotScope::Platform {
            return Some(json!({"ok": false, "error": "Seul le bot principal crée une application."}));
        }
        return Some(
            create_project(state, workspace, &args)
                .await
                .unwrap_or_else(|e| json!({"ok": false, "error": e})),
        );
    }
    if !is_scoped_tool(scope.scope, name) {
        return None;
    }
    if !state.registry.has(name) {
        return Some(json!({"ok": false, "error": format!("Outil indisponible : {name}.")}));
    }

    let mut args = args;
    let needs_project = !matches!(name, "get_deployment_logs" | "cancel_deployment" | "http_smoke");
    let project_uuid = if needs_project || !scope.project_id.is_empty() || !arg(&args, "project_uuid").is_empty()
    {
        match resolve_project_uuid(state, workspace, scope, &args).await {
            Ok(uuid) => Some(uuid),
            Err(e) if matches!(name, "get_deployment_logs" | "cancel_deployment" | "http_smoke") => {
                if scope.scope == BotScope::App {
                    Some(scope.project_id.clone())
                } else if name == "http_smoke" && !arg(&args, "url").is_empty() {
                    None
                } else {
                    return Some(json!({"ok": false, "error": e}));
                }
            }
            Err(e) => return Some(json!({"ok": false, "error": e})),
        }
    } else {
        None
    };

    if matches!(name, "get_deployment_logs" | "cancel_deployment") {
        let dep = arg(&args, "deployment_uuid");
        if dep.is_empty() {
            return Some(json!({"ok": false, "error": "Indique le déploiement."}));
        }
        let expected = if scope.scope == BotScope::App {
            Some(scope.project_id.as_str())
        } else {
            project_uuid.as_deref()
        };
        if let Err(e) = deployment_in_workspace(state, workspace, &dep, expected).await {
            return Some(json!({"ok": false, "error": e}));
        }
    }

    if let Some(uuid) = project_uuid.as_deref() {
        args = inject_project(args, uuid);
        if matches!(name, "github_list_prs" | "read_github_file") {
            fill_github(state, workspace, uuid, &mut args).await;
        }
        if name == "http_smoke" {
            fill_smoke_url(state, workspace, uuid, &mut args).await;
        }
    }

    match state.registry.execute(name, args).await {
        Ok(v) => Some(v),
        Err(e) => Some(json!({"ok": false, "error": e.to_string()})),
    }
}

/// Ouvre le bot dédié d'une app, ou le crée s'il n'existe pas encore.
pub async fn ensure_project_bot(
    state: &AppState,
    idn: &Identity,
    project_uuid: &str,
) -> Result<String, ApiError> {
    let project = project_in_workspace(state, &idn.workspace, project_uuid)
        .await
        .map_err(|_| assistant::not_found("Application introuvable."))?;
    let existing: Option<(String,)> = sqlx::query_as(
        r#"SELECT id FROM assistant_bots
           WHERE user_uuid = $1 AND project_id = $2
           LIMIT 1"#,
    )
    .bind(&idn.user)
    .bind(project_uuid)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::from)?;
    if let Some((id,)) = existing {
        return Ok(id);
    }
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM assistant_bots WHERE user_uuid = $1")
        .bind(&idn.user)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::from)?;
    if count.0 >= assistant::MAX_BOTS {
        return Err(assistant::bad("Trop de bots."));
    }
    let name = assistant::clean_bot_name(&project.1).unwrap_or_else(|_| "App".into());
    let id = assistant::insert_bot_with(
        state,
        idn,
        &name,
        "tile",
        "blue",
        false,
        false,
        "",
    )
    .await?;
    sqlx::query("UPDATE assistant_bots SET project_id = $2, updated_at = now() WHERE id = $1")
        .bind(&id)
        .bind(project_uuid)
        .execute(&state.pool)
        .await
        .map_err(ApiError::from)?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_repo_parses_url_ssh_and_short_form() {
        assert_eq!(
            split_github_repo("https://github.com/acme/vigie.git"),
            Some(("acme".into(), "vigie".into()))
        );
        assert_eq!(
            split_github_repo("git@github.com:acme/vigie.git"),
            Some(("acme".into(), "vigie".into()))
        );
        assert_eq!(
            split_github_repo("acme/vigie"),
            Some(("acme".into(), "vigie".into()))
        );
        assert_eq!(split_github_repo(""), None);
    }
}
