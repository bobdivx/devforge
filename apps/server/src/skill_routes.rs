//! API de gestion des skills (page `/app/skills`) et accord des agents de projet.

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    routing::{get, post},
    Json, Router,
};
use devforge_agent::skills::{self, data_dir};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::routes::ApiError;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/skills", get(list_skills).post(upsert_skill))
        .route("/api/v1/skills/{id}", get(get_skill).delete(delete_skill))
        .route("/api/v1/skill-approvals/{id}", post(decide_skill))
}

async fn workspace(state: &AppState, headers: &HeaderMap) -> Result<String, ApiError> {
    let (_user, team) = crate::auth_routes::current_workspace(state, headers)
        .await
        .map_err(ApiError::from_auth)?;
    Ok(team.uuid)
}

async fn project_in_workspace(
    state: &AppState,
    workspace: &str,
    project: &str,
) -> Result<(), ApiError> {
    let found: Option<String> =
        sqlx::query_scalar("SELECT uuid FROM projects WHERE uuid = $1 AND workspace_uuid = $2")
            .bind(project)
            .bind(workspace)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::from)?;
    if found.is_none() {
        return Err(ApiError::not_found("projet"));
    }
    Ok(())
}

#[derive(Deserialize, Default)]
struct ListQuery {
    #[serde(default)]
    project_uuid: Option<String>,
}

async fn list_skills(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace(&state, &headers).await?;
    let project = q
        .project_uuid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(p) = project {
        project_in_workspace(&state, &ws, p).await?;
    }
    let skills = skills::catalog_for(&data_dir(), &ws, project, true);
    let pending = list_pending(&ws);
    Ok(Json(
        json!({ "data": { "skills": skills, "pending": pending } }),
    ))
}

fn list_pending(workspace: &str) -> Vec<Value> {
    let dir = data_dir().join("skills").join(workspace).join("pending");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ent in entries.flatten() {
        let path = ent.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(v) = serde_json::from_str::<skills::PendingSkill>(&raw) {
                if !v.approved {
                    out.push(json!({
                        "id": v.id,
                        "project_uuid": v.project_uuid,
                        "action": v.action,
                        "summary": v.summary,
                    }));
                }
            }
        }
    }
    out
}

#[derive(Deserialize, Default)]
struct UpsertBody {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    markdown: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    project_uuid: Option<String>,
}

async fn upsert_skill(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<UpsertBody>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace(&state, &headers).await?;
    let project = body
        .project_uuid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(p) = project {
        project_in_workspace(&state, &ws, p).await?;
    }
    let (name, description, text, source) = materialize(&body).await?;
    let meta = skills::write_skill(
        &data_dir(),
        &ws,
        project,
        body.id.as_deref(),
        &name,
        &description,
        &text,
        source.as_deref(),
    )
    .map_err(ApiError::message)?;
    Ok(Json(json!({ "data": meta })))
}

async fn materialize(
    body: &UpsertBody,
) -> Result<(String, String, String, Option<String>), ApiError> {
    if !body.markdown.trim().is_empty() {
        let (name, description, text) =
            skills::parse_skill_md(&body.markdown).map_err(ApiError::message)?;
        return Ok((name, description, text, None));
    }
    if !body.url.trim().is_empty() {
        let page = devforge_agent::web::fetch_public(
            body.url.trim(),
            devforge_agent::web::FetchPolicy::public_page(),
        )
        .await
        .map_err(ApiError::message)?;
        let raw = String::from_utf8_lossy(&page.bytes);
        let (name, description, text) = skills::parse_skill_md(&raw).map_err(ApiError::message)?;
        return Ok((name, description, text, Some(body.url.trim().to_string())));
    }
    if body.name.trim().is_empty() || body.body.trim().is_empty() {
        return Err(ApiError::message("Nom et consignes requis."));
    }
    Ok((
        body.name.trim().to_string(),
        body.description.trim().to_string(),
        body.body.trim().to_string(),
        None,
    ))
}

#[derive(Deserialize, Default)]
struct ScopeQuery {
    #[serde(default)]
    project_uuid: Option<String>,
}

async fn get_skill(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<ScopeQuery>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace(&state, &headers).await?;
    let project = q
        .project_uuid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(p) = project {
        project_in_workspace(&state, &ws, p).await?;
    }
    let skill =
        skills::load_skill(&data_dir(), &ws, project, true, &id).map_err(ApiError::message)?;
    Ok(Json(json!({
        "data": {
            "id": skill.meta.id,
            "name": skill.meta.name,
            "description": skill.meta.description,
            "scope": skill.meta.scope,
            "project_uuid": skill.meta.project_uuid,
            "source": skill.meta.source,
            "body": skill.body,
        }
    })))
}

async fn delete_skill(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<ScopeQuery>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace(&state, &headers).await?;
    let project = q
        .project_uuid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(p) = project {
        project_in_workspace(&state, &ws, p).await?;
        skills::delete_skill(&data_dir(), &ws, Some(p), &id).map_err(ApiError::message)?;
    } else {
        skills::delete_skill(&data_dir(), &ws, None, &id).map_err(ApiError::message)?;
    }
    Ok(Json(json!({ "ok": true, "removed": id })))
}

#[derive(Deserialize)]
struct DecideBody {
    approve: bool,
}

async fn decide_skill(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<DecideBody>,
) -> Result<Json<Value>, ApiError> {
    let ws = workspace(&state, &headers).await?;
    let pending = skills::load_pending(&data_dir(), &ws, &id).map_err(ApiError::message)?;
    project_in_workspace(&state, &ws, &pending.project_uuid).await?;
    if !body.approve {
        skills::delete_pending(&data_dir(), &ws, &id);
        return Ok(Json(json!({ "ok": true, "approved": false })));
    }
    let result = skills::apply_pending(&data_dir(), &pending).map_err(ApiError::message)?;
    skills::delete_pending(&data_dir(), &ws, &id);
    Ok(Json(
        json!({ "ok": true, "approved": true, "result": result }),
    ))
}
