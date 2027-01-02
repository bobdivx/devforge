//! Assistant personnel : conversation, mémoire, MCP, routines et accords.
//!
//! Les secrets (jetons MCP, clé LLM, jeton de webhook) ne sortent pas des réponses.
//! Le jeton de webhook n'est renvoyé qu'une fois, à la création ou à la rotation.

use std::time::Duration;

use async_trait::async_trait;
use axum::{
    body::Body,
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::Response,
    routing::{get, post},
    Json, Router,
};
use devforge_agent::{memory_ctx, AgentChatContext};
use devforge_assistant::{
    alert_reason, dispatch_memory_scoped, dispatch_python, due,
    friendly_llm_error, inject_memory, new_webhook_token, quiet_routine_reply, requires_approval,
    system_prompt_for, token_hash, validate_routine, AlertKind, BotScope, Engine, LoopOutcome,
    RoutineDraft, ToolHost, ToolPolicy, ToolTrace,
};
use devforge_llm::{ChatMessage, ChatRequest};
use devforge_shared::log_redact::redact_log_text;
use devforge_shared::redact::redact_json;
use devforge_shared::ToolDefinition;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::routes::ApiError;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/assistant", get(home))
        .route("/api/v1/assistant/bots", post(create_bot))
        .route(
            "/api/v1/assistant/bots/{id}",
            get(open_bot).patch(update_bot).delete(delete_bot),
        )
        .route(
            "/api/v1/assistant/projects/{uuid}/bot",
            get(open_project_bot).post(open_project_bot),
        )
        .route("/api/v1/assistant/bots/{id}/library", get(library))
        .route("/api/v1/assistant/bots/{id}/template", get(template))
        .route("/api/v1/assistant/threads", post(new_thread))
        .route("/api/v1/assistant/threads/{id}", get(thread_state))
        .route(
            "/api/v1/assistant/threads/{id}/messages",
            post(post_message),
        )
        .route("/api/v1/assistant/threads/{id}/files", post(upload_file))
        .route("/api/v1/assistant/files/{id}", get(download_file))
        .route("/api/v1/assistant/approvals/{id}", post(decide))
        .route("/api/v1/assistant/host/grant", post(grant_host_access))
        .route(
            "/api/v1/assistant/routines",
            get(list_routines).post(create_routine),
        )
        .route(
            "/api/v1/assistant/routines/{id}",
            axum::routing::patch(update_routine).delete(delete_routine),
        )
        .route(
            "/api/v1/assistant/routines/{id}/trigger",
            post(trigger_routine),
        )
        .route("/api/v1/assistant/routines/{id}/runs", get(list_runs))
        .route(
            "/api/v1/assistant/policies",
            get(list_policies).put(put_policy),
        )
        .route("/api/v1/assistant/notices/read", post(read_notices))
        .route("/api/v1/assistant/hooks/{token}", post(webhook))
}

pub async fn migrate(pool: &sqlx::PgPool) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"CREATE TABLE IF NOT EXISTS assistant_threads (
            id TEXT PRIMARY KEY,
            user_uuid TEXT NOT NULL,
            workspace_uuid TEXT NOT NULL,
            title TEXT NOT NULL DEFAULT 'Assistant',
            created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
        )"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_assistant_threads_user ON assistant_threads (user_uuid, updated_at DESC)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"CREATE TABLE IF NOT EXISTS assistant_messages (
            id TEXT PRIMARY KEY,
            thread_id TEXT NOT NULL,
            role TEXT NOT NULL,
            content TEXT NOT NULL DEFAULT '',
            tool_calls_json TEXT NOT NULL DEFAULT '[]',
            created_at TIMESTAMPTZ NOT NULL DEFAULT now()
        )"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_assistant_messages_thread ON assistant_messages (thread_id, created_at)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"CREATE TABLE IF NOT EXISTS assistant_approvals (
            id TEXT PRIMARY KEY,
            thread_id TEXT NOT NULL,
            user_uuid TEXT NOT NULL,
            message_id TEXT NOT NULL,
            call_id TEXT NOT NULL,
            tool_name TEXT NOT NULL,
            arguments_json TEXT NOT NULL,
            context_json TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending',
            message_fr TEXT NOT NULL,
            created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            resolved_at TIMESTAMPTZ
        )"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_assistant_approvals_thread ON assistant_approvals (thread_id, status)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"CREATE TABLE IF NOT EXISTS assistant_routines (
            id TEXT PRIMARY KEY,
            user_uuid TEXT NOT NULL,
            workspace_uuid TEXT NOT NULL,
            thread_id TEXT NOT NULL,
            name TEXT NOT NULL,
            prompt TEXT NOT NULL,
            cron_expression TEXT NOT NULL,
            timezone TEXT NOT NULL DEFAULT 'Europe/Paris',
            enabled BOOLEAN NOT NULL DEFAULT TRUE,
            webhook_hash TEXT NOT NULL DEFAULT '',
            last_status TEXT,
            last_summary TEXT,
            last_run_at TIMESTAMPTZ,
            next_run_at TIMESTAMPTZ,
            created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
        )"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_assistant_routines_due ON assistant_routines (enabled, next_run_at)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_assistant_routines_hook ON assistant_routines (webhook_hash) WHERE webhook_hash <> ''",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"CREATE TABLE IF NOT EXISTS assistant_routine_runs (
            id TEXT PRIMARY KEY,
            routine_id TEXT NOT NULL,
            status TEXT NOT NULL,
            summary TEXT NOT NULL DEFAULT '',
            notified BOOLEAN NOT NULL DEFAULT FALSE,
            trigger_kind TEXT NOT NULL,
            started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            finished_at TIMESTAMPTZ
        )"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_assistant_routine_runs ON assistant_routine_runs (routine_id, started_at DESC)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"CREATE TABLE IF NOT EXISTS assistant_notices (
            id TEXT PRIMARY KEY,
            user_uuid TEXT NOT NULL,
            kind TEXT NOT NULL,
            title TEXT NOT NULL,
            body TEXT NOT NULL,
            created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            read_at TIMESTAMPTZ
        )"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_assistant_notices_user ON assistant_notices (user_uuid, created_at DESC)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"CREATE TABLE IF NOT EXISTS assistant_tool_policies (
            user_uuid TEXT NOT NULL,
            policy_key TEXT NOT NULL,
            requires_approval BOOLEAN NOT NULL,
            updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            PRIMARY KEY (user_uuid, policy_key)
        )"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"CREATE TABLE IF NOT EXISTS assistant_bots (
            id TEXT PRIMARY KEY,
            user_uuid TEXT NOT NULL,
            workspace_uuid TEXT NOT NULL,
            name TEXT NOT NULL,
            shape TEXT NOT NULL DEFAULT 'pebble',
            color TEXT NOT NULL DEFAULT 'teal',
            pinned BOOLEAN NOT NULL DEFAULT FALSE,
            is_default BOOLEAN NOT NULL DEFAULT FALSE,
            last_read_at TIMESTAMPTZ,
            created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
        )"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "ALTER TABLE assistant_bots ADD COLUMN IF NOT EXISTS instructions TEXT NOT NULL DEFAULT ''",
    )
    .execute(pool)
    .await?;
    sqlx::query("ALTER TABLE assistant_bots ADD COLUMN IF NOT EXISTS project_id TEXT")
        .execute(pool)
        .await?;
    sqlx::query(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_assistant_bots_project ON assistant_bots (user_uuid, project_id) WHERE project_id IS NOT NULL AND project_id <> ''",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_assistant_bots_user ON assistant_bots (user_uuid, updated_at DESC)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_assistant_bots_default ON assistant_bots (user_uuid) WHERE is_default",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "ALTER TABLE assistant_threads ADD COLUMN IF NOT EXISTS bot_id TEXT NOT NULL DEFAULT ''",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "ALTER TABLE assistant_routines ADD COLUMN IF NOT EXISTS bot_id TEXT NOT NULL DEFAULT ''",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "ALTER TABLE assistant_routines ADD COLUMN IF NOT EXISTS last_error TEXT",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_assistant_threads_bot ON assistant_threads (bot_id, updated_at DESC)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "ALTER TABLE assistant_messages ADD COLUMN IF NOT EXISTS attachments_json TEXT NOT NULL DEFAULT '[]'",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "ALTER TABLE assistant_messages ADD COLUMN IF NOT EXISTS cards_json TEXT NOT NULL DEFAULT '[]'",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"CREATE TABLE IF NOT EXISTS assistant_attachments (
            id TEXT PRIMARY KEY,
            user_uuid TEXT NOT NULL,
            workspace_uuid TEXT NOT NULL DEFAULT '',
            bot_id TEXT NOT NULL DEFAULT '',
            thread_id TEXT NOT NULL DEFAULT '',
            message_id TEXT NOT NULL DEFAULT '',
            name TEXT NOT NULL,
            mime TEXT NOT NULL DEFAULT 'application/octet-stream',
            size_bytes BIGINT NOT NULL DEFAULT 0,
            created_at TIMESTAMPTZ NOT NULL DEFAULT now()
        )"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_assistant_attachments_bot ON assistant_attachments (bot_id, created_at DESC)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_assistant_attachments_thread ON assistant_attachments (thread_id, created_at DESC)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"CREATE TABLE IF NOT EXISTS assistant_turns (
            id TEXT PRIMARY KEY,
            thread_id TEXT NOT NULL,
            user_uuid TEXT NOT NULL,
            bot_id TEXT NOT NULL DEFAULT '',
            user_message_id TEXT NOT NULL DEFAULT '',
            approval_id TEXT NOT NULL DEFAULT '',
            kind TEXT NOT NULL DEFAULT 'chat',
            status TEXT NOT NULL DEFAULT 'queued',
            payload_json TEXT NOT NULL DEFAULT '{}',
            error TEXT NOT NULL DEFAULT '',
            created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
        )"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_assistant_turns_thread ON assistant_turns (thread_id, created_at DESC)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_assistant_turns_open ON assistant_turns (status, created_at)",
    )
    .execute(pool)
    .await?;
    backfill_bots(pool).await?;
    Ok(())
}

/// Conversations et routines v1 sans bot : un bot « Assistant » par compte, rien n'est effacé.
async fn backfill_bots(pool: &sqlx::PgPool) -> Result<(), sqlx::Error> {
    let users: Vec<(String, String)> = sqlx::query_as(
        r#"SELECT DISTINCT ON (user_uuid) user_uuid, workspace_uuid
           FROM assistant_threads t
           WHERE NOT EXISTS (SELECT 1 FROM assistant_bots b WHERE b.user_uuid = t.user_uuid)
           ORDER BY user_uuid, updated_at DESC"#,
    )
    .fetch_all(pool)
    .await?;
    for (user, workspace) in users {
        let id = Uuid::new_v4().to_string();
        sqlx::query(
            r#"INSERT INTO assistant_bots
               (id, user_uuid, workspace_uuid, name, shape, color, pinned, is_default, last_read_at)
               VALUES ($1, $2, $3, 'DevForge', 'pebble', 'teal', TRUE, TRUE, now())"#,
        )
        .bind(&id)
        .bind(&user)
        .bind(&workspace)
        .execute(pool)
        .await?;
    }
    sqlx::query(
        r#"UPDATE assistant_threads AS t
           SET bot_id = b.id
           FROM assistant_bots AS b
           WHERE t.user_uuid = b.user_uuid
             AND b.is_default = TRUE
             AND t.bot_id = ''"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"UPDATE assistant_routines AS r
           SET bot_id = t.bot_id
           FROM assistant_threads AS t
           WHERE r.thread_id = t.id
             AND r.bot_id = ''
             AND t.bot_id <> ''"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "UPDATE assistant_bots SET name = 'DevForge', pinned = TRUE, updated_at = now() WHERE is_default = TRUE AND name = 'Assistant'",
    )
    .execute(pool)
    .await?;
    sqlx::query("UPDATE assistant_bots SET pinned = TRUE WHERE is_default = TRUE AND pinned = FALSE")
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn run_loop(state: AppState) {
    kick(state.clone());
    // Premier passage tout de suite : une routine en retard après un redémarrage ne doit pas attendre 30 s.
    if let Err(e) = tick(&state).await {
        tracing::warn!(error = %e, "routines de l'assistant");
    }
    let mut interval = tokio::time::interval(Duration::from_secs(30));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval.tick().await;
    loop {
        interval.tick().await;
        if let Err(e) = tick(&state).await {
            tracing::warn!(error = %e, "routines de l'assistant");
        }
        // Un tour resté en file après un redémarrage reprend ici, sans bloquer le tick suivant.
        kick(state.clone());
    }
}

/// Événements pour la boîte de réception mobile. Seulement ce qui mérite une alerte.
pub async fn notices_since(
    pool: &sqlx::PgPool,
    user_uuid: &str,
    since: &str,
) -> Vec<NoticeEvent> {
    let rows: Vec<(String, String, String, String, String)> = sqlx::query_as(
        r#"SELECT id, kind, title, body, created_at::text
           FROM assistant_notices
           WHERE user_uuid = $1 AND created_at > $2::timestamptz
           ORDER BY created_at DESC LIMIT 30"#,
    )
    .bind(user_uuid)
    .bind(since)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    rows.into_iter()
        .map(|(id, kind, title, body, created_at)| NoticeEvent {
            id,
            kind,
            title,
            body,
            created_at,
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct NoticeEvent {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct UnreadBotMessage {
    pub bot_id: String,
    pub bot_name: String,
    pub message_id: String,
    pub preview: String,
    pub created_at: String,
}

/// Messages d'assistant non lus, pour la notification téléphone.
pub async fn unread_messages_since(
    pool: &sqlx::PgPool,
    user_uuid: &str,
    since: &str,
) -> Vec<UnreadBotMessage> {
    let rows: Vec<(String, String, String, String, String)> = sqlx::query_as(
        r#"SELECT b.id, b.name, m.id, m.content,
                  to_char(m.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"')
           FROM assistant_messages m
           JOIN assistant_threads t ON t.id = m.thread_id
           JOIN assistant_bots b ON b.id = t.bot_id
           WHERE b.user_uuid = $1
             AND m.role = 'assistant'
             AND m.created_at > $2::timestamptz
             AND (b.last_read_at IS NULL OR m.created_at > b.last_read_at)
             AND length(trim(m.content)) > 0
           ORDER BY m.created_at DESC
           LIMIT 30"#,
    )
    .bind(user_uuid)
    .bind(since)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    rows.into_iter()
        .filter(|(_, _, _, content, _)| !quiet_routine_reply(content))
        .map(|(bot_id, bot_name, message_id, content, created_at)| UnreadBotMessage {
            bot_id,
            bot_name,
            message_id,
            preview: clip(&content, 180),
            created_at,
        })
        .collect()
}

#[derive(Clone)]
pub(crate) struct Identity {
    pub(crate) user: String,
    pub(crate) workspace: String,
}

pub(crate) fn identity(user: impl Into<String>, workspace: impl Into<String>) -> Identity {
    Identity {
        user: user.into(),
        workspace: workspace.into(),
    }
}

pub(crate) fn api_error_message(err: ApiError) -> String {
    err.message
}

async fn auth(state: &AppState, headers: &HeaderMap) -> Result<Identity, ApiError> {
    let (user, team) = crate::auth_routes::current_workspace(state, headers)
        .await
        .map_err(ApiError::from_auth)?;
    Ok(Identity {
        user: user.uuid,
        workspace: team.uuid,
    })
}

pub(crate) fn not_found(msg: impl Into<String>) -> ApiError {
    ApiError {
        status: StatusCode::NOT_FOUND,
        message: msg.into(),
    }
}

pub(crate) fn bad(msg: impl Into<String>) -> ApiError {
    ApiError::message(msg)
}

pub(crate) struct ThreadRow {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) bot_id: String,
}

fn thread_of(row: (String, String, String)) -> ThreadRow {
    ThreadRow {
        id: row.0,
        title: row.1,
        bot_id: row.2,
    }
}

async fn latest_thread(state: &AppState, idn: &Identity) -> Result<Option<ThreadRow>, ApiError> {
    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT id, title, COALESCE(bot_id, '') FROM assistant_threads WHERE user_uuid = $1 ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(&idn.user)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::from)?;
    Ok(row.map(thread_of))
}

pub(crate) async fn latest_thread_for_bot(
    state: &AppState,
    idn: &Identity,
    bot_id: &str,
) -> Result<Option<ThreadRow>, ApiError> {
    let row: Option<(String, String, String)> = sqlx::query_as(
        r#"SELECT id, title, COALESCE(bot_id, '') FROM assistant_threads
           WHERE user_uuid = $1 AND bot_id = $2 ORDER BY updated_at DESC LIMIT 1"#,
    )
    .bind(&idn.user)
    .bind(bot_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::from)?;
    Ok(row.map(thread_of))
}

pub(crate) async fn insert_thread(state: &AppState, idn: &Identity, bot_id: &str) -> Result<ThreadRow, ApiError> {
    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO assistant_threads (id, user_uuid, workspace_uuid, title, bot_id) VALUES ($1, $2, $3, 'Assistant', $4)",
    )
    .bind(&id)
    .bind(&idn.user)
    .bind(&idn.workspace)
    .bind(bot_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;
    Ok(ThreadRow {
        id,
        title: "Assistant".into(),
        bot_id: bot_id.to_string(),
    })
}

async fn require_thread(state: &AppState, idn: &Identity, id: &str) -> Result<ThreadRow, ApiError> {
    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT id, title, COALESCE(bot_id, '') FROM assistant_threads WHERE id = $1 AND user_uuid = $2",
    )
    .bind(id)
    .bind(&idn.user)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::from)?;
    row.map(thread_of)
        .ok_or_else(|| not_found("Discussion introuvable."))
}

async fn touch_thread(state: &AppState, thread_id: &str, title: Option<&str>) {
    if let Some(title) = title {
        let _ = sqlx::query(
            "UPDATE assistant_threads SET title = $2, updated_at = now() WHERE id = $1",
        )
        .bind(thread_id)
        .bind(title)
        .execute(&state.pool)
        .await;
    } else {
        let _ = sqlx::query("UPDATE assistant_threads SET updated_at = now() WHERE id = $1")
            .bind(thread_id)
            .execute(&state.pool)
            .await;
    }
}

async fn save_message(
    state: &AppState,
    thread_id: &str,
    role: &str,
    content: &str,
    tools: &Value,
) -> Result<String, ApiError> {
    save_message_rich(state, thread_id, role, content, tools, &json!([]), &json!([])).await
}

async fn save_message_rich(
    state: &AppState,
    thread_id: &str,
    role: &str,
    content: &str,
    tools: &Value,
    attachments: &Value,
    cards: &Value,
) -> Result<String, ApiError> {
    let id = Uuid::new_v4().to_string();
    let tools = tools.to_string();
    sqlx::query(
        r#"INSERT INTO assistant_messages
           (id, thread_id, role, content, tool_calls_json, attachments_json, cards_json)
           VALUES ($1, $2, $3, $4, $5, $6, $7)"#,
    )
    .bind(&id)
    .bind(thread_id)
    .bind(role)
    .bind(content)
    .bind(&tools)
    .bind(attachments.to_string())
    .bind(cards.to_string())
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;
    Ok(id)
}

pub(crate) struct MsgRow {
    pub(crate) id: String,
    pub(crate) role: String,
    pub(crate) content: String,
    pub(crate) tool_calls_json: String,
    pub(crate) attachments_json: String,
    pub(crate) cards_json: String,
    pub(crate) created_at: String,
}

pub(crate) async fn load_messages(state: &AppState, thread_id: &str, limit: i64) -> Result<Vec<MsgRow>, ApiError> {
    let rows: Vec<(String, String, String, String, String, String, String)> = sqlx::query_as(
        r#"SELECT id, role, content, tool_calls_json,
                  COALESCE(attachments_json, '[]'), COALESCE(cards_json, '[]'), created_at::text
           FROM (
             SELECT id, role, content, tool_calls_json, attachments_json, cards_json, created_at
             FROM assistant_messages WHERE thread_id = $1
             ORDER BY created_at DESC LIMIT $2
           ) recent ORDER BY created_at ASC"#,
    )
    .bind(thread_id)
    .bind(limit)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::from)?;
    Ok(rows
        .into_iter()
        .map(|(id, role, content, tool_calls_json, attachments_json, cards_json, created_at)| MsgRow {
            id,
            role,
            content,
            tool_calls_json,
            attachments_json,
            cards_json,
            created_at,
        })
        .collect())
}

fn public_tools(raw: &str) -> Value {
    let v: Value = serde_json::from_str(raw).unwrap_or_else(|_| json!([]));
    let Some(arr) = v.as_array() else {
        return json!([]);
    };
    Value::Array(
        arr.iter()
            .map(|call| {
                let name = call.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let result = call.get("result").cloned().unwrap_or(Value::Null);
                json!({
                    "name": name,
                    "result": redact_json(&result),
                })
            })
            .collect(),
    )
}

pub(crate) fn message_json(m: &MsgRow) -> Value {
    let attachments: Value = serde_json::from_str(&m.attachments_json).unwrap_or_else(|_| json!([]));
    let cards: Value = serde_json::from_str(&m.cards_json).unwrap_or_else(|_| json!([]));
    json!({
        "id": m.id,
        "role": m.role,
        "content": m.content,
        "tool_calls": public_tools(&m.tool_calls_json),
        "attachments": attachments,
        "cards": cards,
        "created_at": m.created_at,
    })
}

fn history_from_with(rows: &[MsgRow], instructions: &str, prompt: &str) -> Vec<ChatMessage> {
    let mut messages = vec![ChatMessage::system(prompt.to_string())];
    let extra = instructions.trim();
    if !extra.is_empty() {
        messages.push(ChatMessage::system(format!(
            "Consignes de ce bot :\n{extra}"
        )));
    }
    for row in rows {
        match row.role.as_str() {
            "assistant" => {
                let mut text = row.content.clone();
                for prompt in crate::assistant_live::card_prompts(&row.cards_json) {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&prompt);
                }
                messages.push(ChatMessage::assistant(text));
            }
            "user" => {
                let names = crate::assistant_live::attachment_names(&row.attachments_json);
                messages.push(ChatMessage::user(crate::assistant_live::model_user_text(&row.content, &names)));
            }
            _ => {}
        }
    }
    messages
}

pub(crate) async fn load_policies(state: &AppState, user: &str) -> Vec<ToolPolicy> {
    let rows: Vec<(String, bool)> = sqlx::query_as(
        "SELECT policy_key, requires_approval FROM assistant_tool_policies WHERE user_uuid = $1",
    )
    .bind(user)
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    rows.into_iter()
        .map(|(key, requires_approval)| ToolPolicy {
            key,
            requires_approval,
        })
        .collect()
}

struct LiveHost {
    state: AppState,
    user: String,
    workspace: String,
    thread_id: String,
    bot_id: String,
    depth: u8,
    policies: Vec<ToolPolicy>,
    scope: crate::assistant_apps::BotScopeRow,
}

async fn live_host(
    state: &AppState,
    user: &str,
    workspace: String,
    thread_id: String,
    bot_id: String,
    depth: u8,
    policies: Vec<ToolPolicy>,
) -> LiveHost {
    let scope = crate::assistant_apps::load_scope(state, user, &bot_id).await;
    LiveHost {
        state: state.clone(),
        user: user.to_string(),
        workspace,
        thread_id,
        bot_id,
        depth,
        policies,
        scope,
    }
}

async fn bot_prompt(state: &AppState, user: &str, bot_id: &str) -> String {
    let scope = crate::assistant_apps::load_scope(state, user, bot_id).await;
    system_prompt_for(scope.scope, &scope.project_name)
}

#[async_trait]
impl ToolHost for LiveHost {
    fn definitions(&self) -> Vec<ToolDefinition> {
        crate::assistant_apps::definitions(self.scope.scope)
    }
    fn policies(&self) -> Vec<ToolPolicy> {
        self.policies.clone()
    }
    async fn call(&self, name: &str, args: Value) -> Value {
        match exec_tool(self, name, args).await {
            Ok(v) => redact_json(&v),
            Err(e) => json!({"ok": false, "error": redact_log_text(&e)}),
        }
    }
}

async fn exec_tool(host: &LiveHost, name: &str, args: Value) -> Result<Value, String> {
    if let Some(store) = host.state.registry.memory() {
        let bot = if host.bot_id.is_empty() {
            None
        } else {
            Some(host.bot_id.as_str())
        };
        if let Some(v) = dispatch_memory_scoped(store.as_ref(), &host.user, bot, name, &args).await {
            return Ok(v);
        }
    } else if matches!(name, "memory_search" | "memory_write" | "memory_forget") {
        return Ok(json!({"ok": false, "error": "La mémoire n'est pas disponible."}));
    }
    if let Some(v) = crate::assistant_apps::dispatch(
        &host.state,
        &host.workspace,
        &host.scope,
        name,
        args.clone(),
    )
    .await
    {
        return Ok(v);
    }
    if let Some(v) = crate::assistant_skills::dispatch(
        &host.state,
        &host.workspace,
        &host.scope,
        name,
        &args,
    )
    .await
    {
        return Ok(v);
    }
    if let Some(v) = crate::assistant_mcp_install::dispatch(
        &host.state,
        &host.user,
        &host.workspace,
        &host.thread_id,
        name,
        &args,
    )
    .await
    {
        return Ok(v);
    }
    match name {
        "list_projects" => list_projects(&host.state, &host.workspace).await,
        "get_project" => {
            if host.scope.scope == BotScope::App {
                let mut scoped = args.clone();
                if scoped.get("project_uuid").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
                    scoped["project_uuid"] = json!(host.scope.project_id);
                } else if scoped.get("project_uuid").and_then(|v| v.as_str()) != Some(host.scope.project_id.as_str())
                {
                    return Ok(json!({"ok": false, "error": "Ce bot ne gère que son application."}));
                }
                get_project(&host.state, &host.workspace, &scoped).await
            } else {
                get_project(&host.state, &host.workspace, &args).await
            }
        }
        "mcp_list_servers" => Ok(list_mcp(&host.state, &host.workspace).await),
        "mcp_list_tools" => list_mcp_tools(&host.state, &host.workspace, &args).await,
        "mcp_call_tool" => call_mcp(&host.state, &host.workspace, &args).await,
        "routine_list" => Ok(routine_list_json(&host.state, &host.user).await?),
        "routine_runs" => routine_runs_json(&host.state, &host.user, &args).await,
        "routine_upsert" => routine_upsert_tool(host, &args).await,
        "routine_delete" => routine_delete_tool(host, &args).await,
        "web_search" => Ok(crate::assistant_web::web_search(&arg(&args, "query")).await),
        "web_fetch" => Ok(devforge_agent::web::web_fetch_rendered(
            &arg(&args, "url"),
            args.get("include_html").and_then(|v| v.as_bool()).unwrap_or(true),
            args.get("include_assets").and_then(|v| v.as_bool()).unwrap_or(true),
            args.get("render").and_then(|v| v.as_bool()),
        )
        .await),
        "run_python" => Ok(dispatch_python(name, &args)
            .await
            .unwrap_or_else(|| json!({"ok": false, "error": "Exécution Python indisponible."}))),
        "list_nodes" => list_nodes(&host.state).await,
        name if crate::host_access::is_host_tool(name) => {
            if host.scope.scope == devforge_assistant::BotScope::App {
                return Ok(json!({"ok": false, "error": "Ce bot d'application ne commande pas la machine."}));
            }
            match crate::host_access::dispatch(&host.state, name, &args).await {
                Ok(v) => Ok(v),
                Err(e) => Ok(json!({"ok": false, "error": e})),
            }
        }
        "routine_trigger" | "run_routine_now" => {
            if host.depth > 0 {
                return Ok(json!({"ok": false, "error": "Déjà dans une routine : je ne lance pas une routine depuis une routine."}));
            }
            let id = resolve_routine_id(&host.state, &host.user, &args).await?;
            if id.is_empty() {
                return Ok(json!({"ok": false, "error": "Indique la veille à lancer."}));
            }
            let end = execute_routine(&host.state, &host.user, &id, "manual", None, 1).await?;
            Ok(json!({"ok": end.status != "failed", "status": end.status, "summary": end.summary, "error": end.error}))
        }
        _ => Ok(json!({"ok": false, "error": format!("Outil inconnu : {name}.")})),
    }
}

fn merge_secret_card(thread_id: &str, mut cards: Value) -> Value {
    if let Some(card) = crate::assistant_mcp_install::take_card(thread_id) {
        if let Some(arr) = cards.as_array_mut() {
            if !arr.iter().any(|c| c.get("kind").and_then(|k| k.as_str()) == Some("mcp_secret")) {
                arr.push(card);
            }
        } else {
            cards = json!([card]);
        }
    }
    cards
}

fn arg(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

pub(crate) async fn list_projects(state: &AppState, workspace: &str) -> Result<Value, String> {
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT uuid, name, status, COALESCE(production_url, '') FROM projects WHERE workspace_uuid = $1 ORDER BY name LIMIT 50",
    )
    .bind(workspace)
    .fetch_all(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(json!({
        "ok": true,
        "projects": rows.into_iter().map(|(uuid, name, status, url)| json!({
            "uuid": uuid, "name": name, "status": status, "url": url,
        })).collect::<Vec<_>>()
    }))
}

async fn list_nodes(state: &AppState) -> Result<Value, String> {
    let nodes = state.cluster.list_nodes().await.map_err(|e| e.to_string())?;
    if nodes.is_empty() {
        return Ok(json!({
            "ok": true,
            "nodes": [{
                "id": "default",
                "name": "local",
                "role": "leader",
                "status": "online",
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "drained": false,
            }]
        }));
    }
    Ok(json!({
        "ok": true,
        "nodes": nodes.into_iter().map(|n| json!({
            "id": n.id,
            "name": n.name,
            "role": n.role,
            "status": n.status,
            "os": n.os,
            "arch": n.arch,
            "drained": n.drained,
            "last_seen_at": n.last_seen_at,
        })).collect::<Vec<_>>()
    }))
}

async fn get_project(state: &AppState, workspace: &str, args: &Value) -> Result<Value, String> {
    let uuid = arg(args, "project_uuid");
    let row: Option<(String, String, String, String)> = sqlx::query_as(
        "SELECT uuid, name, status, COALESCE(production_url, '') FROM projects WHERE uuid = $1 AND workspace_uuid = $2",
    )
    .bind(&uuid)
    .bind(workspace)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    match row {
        Some((uuid, name, status, url)) => Ok(json!({"ok": true, "uuid": uuid, "name": name, "status": status, "url": url})),
        None => Ok(json!({"ok": false, "error": "Application introuvable."})),
    }
}

async fn list_mcp(state: &AppState, workspace: &str) -> Value {
    let servers = state.mcp.clients.list_for_workspace(workspace).await;
    json!({
        "ok": true,
        "servers": servers.iter().map(|s| s.public_view()).collect::<Vec<_>>(),
    })
}

async fn owned_server(state: &AppState, workspace: &str, id: &str) -> Result<(), String> {
    let Some(server) = state.mcp.clients.get(id).await else {
        return Err("Serveur MCP introuvable.".into());
    };
    if !server.workspace_uuid.is_empty() && server.workspace_uuid != workspace {
        return Err("Serveur MCP introuvable.".into());
    }
    Ok(())
}

async fn list_mcp_tools(state: &AppState, workspace: &str, args: &Value) -> Result<Value, String> {
    let server = arg(args, "server");
    if server.is_empty() {
        return Ok(json!({"ok": false, "error": "Indique le serveur."}));
    }
    owned_server(state, workspace, &server).await?;
    match state.mcp.clients.list_remote_tools(&server).await {
        Ok(tools) => Ok(json!({
            "ok": true,
            "tools": tools.into_iter().map(|t| json!({
                "name": t.name,
                "description": t.description.chars().take(240).collect::<String>(),
            })).collect::<Vec<_>>(),
        })),
        Err(e) => Ok(json!({"ok": false, "error": redact_log_text(&e.to_string())})),
    }
}

async fn call_mcp(state: &AppState, workspace: &str, args: &Value) -> Result<Value, String> {
    let server = arg(args, "server");
    let tool = {
        let t = arg(args, "tool");
        if t.is_empty() { arg(args, "tool_name") } else { t }
    };
    if server.is_empty() || tool.is_empty() {
        return Ok(json!({"ok": false, "error": "Indique le serveur et l'outil."}));
    }
    owned_server(state, workspace, &server).await?;
    let arguments = args.get("arguments").cloned().unwrap_or_else(|| json!({}));
    match state.mcp.clients.call_remote_tool(&server, &tool, arguments).await {
        Ok(v) => Ok(redact_json(&v)),
        Err(e) => Ok(json!({"ok": false, "error": redact_log_text(&e.to_string())})),
    }
}

pub(crate) struct RunEnd {
    pub(crate) status: String,
    pub(crate) summary: String,
    pub(crate) error: Option<String>,
}

pub(crate) async fn routine_owned(state: &AppState, user: &str, id: &str) -> Result<RoutineMeta, String> {
    let row: Option<(String, String, String, String, String, bool, Option<String>, String, String)> = sqlx::query_as(
        r#"SELECT id, thread_id, name, prompt, cron_expression, enabled, last_status, timezone, COALESCE(bot_id, '')
           FROM assistant_routines WHERE id = $1 AND user_uuid = $2"#,
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    let Some((id, thread_id, name, prompt, cron, _enabled, last_status, timezone, bot_id)) = row else {
        return Err("Routine introuvable.".into());
    };
    Ok(RoutineMeta {
        id,
        thread_id,
        name,
        prompt,
        cron,
        last_status,
        timezone,
        bot_id,
    })
}

pub(crate) struct RoutineMeta {
    id: String,
    thread_id: String,
    name: String,
    prompt: String,
    cron: String,
    last_status: Option<String>,
    timezone: String,
    bot_id: String,
}

async fn resolve_routine_id(state: &AppState, user: &str, args: &Value) -> Result<String, String> {
    let id = arg(args, "routine_id");
    if !id.is_empty() {
        let _ = routine_owned(state, user, &id).await?;
        return Ok(id);
    }
    let name = arg(args, "name");
    if name.is_empty() {
        return Ok(String::new());
    }
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT id FROM assistant_routines WHERE user_uuid = $1 AND lower(name) = lower($2) ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(user)
    .bind(&name)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    row.map(|(id,)| id)
        .ok_or_else(|| "Routine introuvable.".into())
}

async fn has_pending(state: &AppState, thread_id: &str) -> bool {
    let row: Option<(bool,)> = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM assistant_approvals WHERE thread_id = $1 AND status = 'pending')",
    )
    .bind(thread_id)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten();
    row.map(|(v,)| v).unwrap_or(false)
}

pub(crate) async fn execute_routine(
    state: &AppState,
    user: &str,
    routine_id: &str,
    trigger: &str,
    note: Option<&str>,
    depth: u8,
) -> Result<RunEnd, String> {
    let routine = routine_owned(state, user, routine_id).await?;
    let thread_id = publish_thread(state, &routine).await?;
    if has_pending(state, &thread_id).await {
        let end = RunEnd {
            status: "needs_decision".into(),
            summary: "Un accord est déjà en attente dans la discussion.".into(),
            error: None,
        };
        finish_run(state, &routine, trigger, &end).await?;
        return Ok(end);
    }
    let workspace = workspace_of(state, &routine.id).await?;
    let mut prompt = routine.prompt.clone();
    if let Some(note) = note.map(str::trim).filter(|s| !s.is_empty()) {
        let note: String = note.chars().take(500).collect();
        prompt.push_str("\n\nNote du déclencheur : ");
        prompt.push_str(&note);
    }
    let user_text = format!("Routine « {} » :\n{}", routine.name, prompt);
    save_message(state, &thread_id, "user", &user_text, &json!([]))
        .await
        .map_err(|e| e.message)?;
    let _ = touch_thread(state, &thread_id, None).await;
    let policies = load_policies(state, user).await;
    let bot_id = if routine.bot_id.is_empty() {
        bot_of_thread(state, &thread_id).await
    } else {
        routine.bot_id.clone()
    };
    let host = live_host(
        state,
        user,
        workspace,
        thread_id.clone(),
        bot_id.clone(),
        depth,
        policies,
    )
    .await;
    let mut messages = vec![ChatMessage::system(bot_prompt(state, user, &bot_id).await)];
    if let Some(extra) = bot_instructions(state, &bot_id).await {
        messages.push(ChatMessage::system(format!("Consignes de ce bot :\n{extra}")));
    }
    messages.push(ChatMessage::user(user_text));
    attach_memory(state, user, &bot_id, &prompt, &mut messages).await;
    let (llm, _mode) = state.llm_for_user(user).await;
    let outcome = Engine { max_rounds: 4 }
        .run(llm.as_ref(), &host, messages)
        .await
        .map_err(|e| friendly_llm_error(&e))?;
    let end = match outcome {
        LoopOutcome::Done { reply, traces } => {
            let (visible, cards) = crate::assistant_live::split_cards(&reply);
            let cards = merge_secret_card(&thread_id, cards);
            let summary = clip(&visible, 500);
            save_message_rich(
                state,
                &thread_id,
                "assistant",
                &visible,
                &traces_json(&traces),
                &json!([]),
                &cards,
            )
            .await
            .map_err(|e| e.message)?;
            let _ = touch_thread(state, &thread_id, None).await;
            RunEnd {
                status: "ok".into(),
                summary,
                error: None,
            }
        }
        LoopOutcome::Paused { pending, messages, traces } => {
            persist_pause(state, user, &thread_id, &pending, &messages, &traces).await?;
            RunEnd {
                status: "needs_decision".into(),
                summary: clip(&pending.message_fr, 500),
                error: None,
            }
        }
    };
    finish_run(state, &routine, trigger, &end).await?;
    Ok(end)
}

/// Le résultat part dans le fil le plus récent du bot, pas dans un ancien fil oublié.
async fn publish_thread(state: &AppState, routine: &RoutineMeta) -> Result<String, String> {
    let bot_id = if routine.bot_id.is_empty() {
        bot_of_thread(state, &routine.thread_id).await
    } else {
        routine.bot_id.clone()
    };
    if bot_id.is_empty() {
        return Ok(routine.thread_id.clone());
    }
    let latest: Option<(String,)> = sqlx::query_as(
        "SELECT id FROM assistant_threads WHERE bot_id = $1 ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(&bot_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    let thread_id = latest
        .map(|(id,)| id)
        .unwrap_or_else(|| routine.thread_id.clone());
    if thread_id != routine.thread_id {
        let _ = sqlx::query("UPDATE assistant_routines SET thread_id = $2, bot_id = $3, updated_at = now() WHERE id = $1")
            .bind(&routine.id)
            .bind(&thread_id)
            .bind(&bot_id)
            .execute(&state.pool)
            .await;
    }
    Ok(thread_id)
}

async fn workspace_of(state: &AppState, routine_id: &str) -> Result<String, String> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT workspace_uuid FROM assistant_routines WHERE id = $1",
    )
    .bind(routine_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    row.map(|(w,)| w).ok_or_else(|| "Routine introuvable.".into())
}

async fn attach_memory(
    state: &AppState,
    user: &str,
    bot_id: &str,
    message: &str,
    messages: &mut Vec<ChatMessage>,
) {
    let Some(store) = state.registry.memory() else {
        return;
    };
    let mut ctx = AgentChatContext::default();
    ctx.user_uuid = Some(user.to_string());
    if !bot_id.is_empty() {
        ctx.agent_uuid = Some(bot_id.to_string());
    }
    let (profile, recall) = memory_ctx::load_blocks(store.as_ref(), &ctx, message).await;
    inject_memory(messages, profile.as_deref(), recall.as_deref());
}

pub(crate) async fn bot_instructions(state: &AppState, bot_id: &str) -> Option<String> {
    if bot_id.trim().is_empty() {
        return None;
    }
    let row: Option<(String,)> =
        sqlx::query_as("SELECT COALESCE(instructions, '') FROM assistant_bots WHERE id = $1")
            .bind(bot_id)
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten();
    row.map(|(text,)| text)
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

async fn bot_of_thread(state: &AppState, thread_id: &str) -> String {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT COALESCE(bot_id, '') FROM assistant_threads WHERE id = $1",
    )
    .bind(thread_id)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten();
    row.map(|(id,)| id).unwrap_or_default()
}

fn traces_json(traces: &[ToolTrace]) -> Value {
    Value::Array(
        traces
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "result": {"ok": t.ok, "summary": t.summary},
                })
            })
            .collect(),
    )
}

pub(crate) fn clip(s: &str, n: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= n {
        t.to_string()
    } else {
        let mut out: String = t.chars().take(n).collect();
        out.push('…');
        out
    }
}

async fn persist_pause(
    state: &AppState,
    user: &str,
    thread_id: &str,
    pending: &devforge_assistant::PendingCall,
    messages: &[ChatMessage],
    traces: &[ToolTrace],
) -> Result<(), String> {
    let message_id = Uuid::new_v4().to_string();
    let approval_id = Uuid::new_v4().to_string();
    let card = json!([{
        "name": pending.name,
        "result": {
            "ok": false,
            "needs_user_action": true,
            "kind": "tool_approval",
            "approval_id": approval_id,
            "message_fr": pending.message_fr,
            "tool": pending.name,
        }
    }]);
    let mut stored = traces_json(traces);
    if let Some(arr) = stored.as_array_mut() {
        if let Some(Value::Array(card_arr)) = Some(card.clone()) {
            arr.extend(card_arr);
        }
    }
    let context = serde_json::to_string(messages).unwrap_or_else(|_| "[]".into());
    let args = pending.arguments.to_string();
    let mut tx = state.pool.begin().await.map_err(|e| e.to_string())?;
    sqlx::query(
        "INSERT INTO assistant_messages (id, thread_id, role, content, tool_calls_json) VALUES ($1, $2, 'assistant', $3, $4)",
    )
    .bind(&message_id)
    .bind(thread_id)
    .bind(&pending.message_fr)
    .bind(stored.to_string())
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    sqlx::query(
        r#"INSERT INTO assistant_approvals
           (id, thread_id, user_uuid, message_id, call_id, tool_name, arguments_json, context_json, message_fr)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)"#,
    )
    .bind(&approval_id)
    .bind(thread_id)
    .bind(user)
    .bind(&message_id)
    .bind(&pending.call_id)
    .bind(&pending.name)
    .bind(&args)
    .bind(&context)
    .bind(&pending.message_fr)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    let _ = touch_thread(state, thread_id, None).await;
    Ok(())
}

async fn finish_run(
    state: &AppState,
    routine: &RoutineMeta,
    trigger: &str,
    end: &RunEnd,
) -> Result<(), String> {
    let reason = alert_reason(routine.last_status.as_deref(), &end.status);
    let notified = reason.is_some();
    sqlx::query(
        r#"INSERT INTO assistant_routine_runs (id, routine_id, status, summary, notified, trigger_kind, finished_at)
           VALUES ($1, $2, $3, $4, $5, $6, now())"#,
    )
    .bind(Uuid::new_v4().to_string())
    .bind(&routine.id)
    .bind(&end.status)
    .bind(&end.summary)
    .bind(notified)
    .bind(trigger)
    .execute(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    schedule_next(state, &routine.id, &routine.cron, &routine.timezone).await?;
    sqlx::query(
        "UPDATE assistant_routines SET last_status = $2, last_summary = $3, last_error = $4, last_run_at = now(), updated_at = now() WHERE id = $1",
    )
    .bind(&routine.id)
    .bind(&end.status)
    .bind(&end.summary)
    .bind(end.error.as_deref())
    .execute(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    if let Some(kind) = reason {
        let user = user_of_routine(state, &routine.id).await.unwrap_or_default();
        if !user.is_empty() {
            let (title, body) = notice_copy(kind, &routine.name, &end.summary);
            let _ = insert_notice(state, &user, &format!("assistant_{}", kind.as_str()), &title, &body).await;
        }
    }
    Ok(())
}

fn notice_copy(kind: AlertKind, name: &str, summary: &str) -> (String, String) {
    let title = match kind {
        AlertKind::Blocked => format!("Routine bloquée · {name}"),
        AlertKind::StatusChanged => format!("Routine mise à jour · {name}"),
        AlertKind::Decision => format!("Ton accord est nécessaire · {name}"),
    };
    (title, clip(summary, 180))
}

async fn user_of_routine(state: &AppState, id: &str) -> Option<String> {
    sqlx::query_as("SELECT user_uuid FROM assistant_routines WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await
        .ok()
        .flatten()
        .map(|(u,): (String,)| u)
}

async fn insert_notice(state: &AppState, user: &str, kind: &str, title: &str, body: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO assistant_notices (id, user_uuid, kind, title, body) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(user)
    .bind(kind)
    .bind(title)
    .bind(body)
    .execute(&state.pool)
    .await?;
    Ok(())
}

pub(crate) async fn schedule_next(state: &AppState, id: &str, cron: &str, tz: &str) -> Result<(), String> {
    schedule_next_pool(&state.pool, id, cron, tz).await
}

pub(crate) async fn schedule_next_pool(
    pool: &sqlx::PgPool,
    id: &str,
    cron: &str,
    tz: &str,
) -> Result<(), String> {
    let next = devforge_cron::next_run_time(cron, Some(tz)).unwrap_or_else(|| {
        // Jamais laisser next_run_at vide ou dans le passé : la routine serait reprise en boucle ou oubliée.
        chrono::Utc::now() + chrono::Duration::minutes(15)
    });
    sqlx::query("UPDATE assistant_routines SET next_run_at = $2, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(next)
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Routines actives dont l'heure est passée, y compris celles rattachées à un bot.
pub(crate) async fn due_routine_ids(pool: &sqlx::PgPool) -> Result<Vec<String>, String> {
    let ids: Vec<(String,)> = sqlx::query_as(
        "SELECT id FROM assistant_routines WHERE enabled AND (next_run_at IS NULL OR next_run_at <= now()) ORDER BY next_run_at NULLS FIRST LIMIT 20",
    )
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(ids.into_iter().map(|(id,)| id).collect())
}

/// Réserve une routine due. Le bail (12 min) couvre un appel de modèle lent, sans double départ.
pub(crate) async fn claim_due_routine(pool: &sqlx::PgPool, id: &str) -> Result<bool, String> {
    let claimed = sqlx::query(
        "UPDATE assistant_routines SET next_run_at = now() + interval '12 minutes', updated_at = now() WHERE id = $1 AND enabled AND (next_run_at IS NULL OR next_run_at <= now())",
    )
    .bind(id)
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?
    .rows_affected();
    Ok(claimed == 1)
}

pub(crate) async fn record_routine_outcome(
    pool: &sqlx::PgPool,
    id: &str,
    cron: &str,
    tz: &str,
    status: &str,
    summary: &str,
    error: Option<&str>,
) -> Result<(), String> {
    schedule_next_pool(pool, id, cron, tz).await?;
    sqlx::query(
        "UPDATE assistant_routines SET last_status = $2, last_summary = $3, last_error = $4, last_run_at = now(), updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(summary)
    .bind(error)
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

async fn tick(state: &AppState) -> Result<(), String> {
    let ids = due_routine_ids(&state.pool).await?;
    if ids.is_empty() {
        return Ok(());
    }
    tracing::info!(count = ids.len(), "routines de l'assistant à rattraper");
    let mut joins = Vec::new();
    let gate = std::sync::Arc::new(tokio::sync::Semaphore::new(3));
    for id in ids {
        if !claim_due_routine(&state.pool, &id).await? {
            continue;
        }
        let state = state.clone();
        let gate = gate.clone();
        joins.push(tokio::spawn(async move {
            let _permit = gate.acquire_owned().await;
            run_claimed_routine(&state, &id).await;
        }));
    }
    for join in joins {
        if let Err(e) = join.await {
            tracing::warn!(error = %e, "routine de l'assistant interrompue");
        }
    }
    Ok(())
}

async fn run_claimed_routine(state: &AppState, id: &str) {
    let Some(user) = user_of_routine(state, id).await else {
        let _ = sqlx::query(
            "UPDATE assistant_routines SET last_status = 'failed', last_error = 'Compte introuvable.', next_run_at = now() + interval '15 minutes', updated_at = now() WHERE id = $1",
        )
        .bind(id)
        .execute(&state.pool)
        .await;
        return;
    };
    let ran = tokio::time::timeout(
        Duration::from_secs(180),
        execute_routine(state, &user, id, "cron", None, 1),
    )
    .await;
    match ran {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => {
            fail_claimed_routine(state, &user, id, &e).await;
        }
        Err(_) => {
            fail_claimed_routine(state, &user, id, "La vérification a dépassé le délai.").await;
        }
    }
}

async fn fail_claimed_routine(state: &AppState, user: &str, id: &str, error: &str) {
    let summary = clip(&redact_log_text(error), 500);
    let meta = routine_owned(state, user, id).await.ok();
    if let Some(meta) = meta {
        let thread_id = publish_thread(state, &meta)
            .await
            .unwrap_or_else(|_| meta.thread_id.clone());
        let _ = save_message(state, &thread_id, "assistant", &summary, &json!([])).await;
        let _ = touch_thread(state, &thread_id, None).await;
        let end = RunEnd {
            status: "failed".into(),
            summary: summary.clone(),
            error: Some(summary),
        };
        if finish_run(state, &meta, "cron", &end).await.is_err() {
            let _ = record_routine_outcome(
                &state.pool,
                &meta.id,
                &meta.cron,
                &meta.timezone,
                "failed",
                &end.summary,
                end.error.as_deref(),
            )
            .await;
        }
    } else {
        let _ = sqlx::query(
            "UPDATE assistant_routines SET last_status = 'failed', last_error = $2, last_run_at = now(), next_run_at = now() + interval '15 minutes', updated_at = now() WHERE id = $1",
        )
        .bind(id)
        .bind(&summary)
        .execute(&state.pool)
        .await;
    }
}

fn webhook_path(token: &str) -> String {
    format!("/api/v1/assistant/hooks/{token}")
}

async fn public_base(state: &AppState, headers: &HeaderMap) -> Option<String> {
    crate::mcp_routes::resolve_public_base_url(state, headers)
        .await
        .ok()
}

async fn routine_list_json(state: &AppState, user: &str) -> Result<Value, String> {
    let rows = load_routine_rows(state, user, "").await?;
    Ok(json!({"ok": true, "routines": rows.iter().map(routine_public).collect::<Vec<_>>()}))
}

pub(crate) struct RoutinePublic {
    pub(crate) id: String,
    pub(crate) bot_id: String,
    pub(crate) name: String,
    pub(crate) prompt: String,
    pub(crate) cron: String,
    pub(crate) timezone: String,
    pub(crate) enabled: bool,
    pub(crate) last_status: Option<String>,
    pub(crate) last_summary: Option<String>,
    pub(crate) last_run_at: Option<String>,
    pub(crate) next_run_at: Option<String>,
    pub(crate) last_error: Option<String>,
    pub(crate) webhook: bool,
}

pub(crate) fn routine_public(r: &RoutinePublic) -> Value {
    json!({
        "id": r.id,
        "bot_id": r.bot_id,
        "name": r.name,
        "prompt": r.prompt,
        "cron": r.cron,
        "timezone": r.timezone,
        "enabled": r.enabled,
        "last_status": r.last_status,
        "last_summary": r.last_summary,
        "last_run_at": r.last_run_at,
        "next_run_at": r.next_run_at,
        "last_error": r.last_error,
        "webhook_configured": r.webhook,
    })
}

pub(crate) async fn load_routine_rows(
    state: &AppState,
    user: &str,
    bot_id: &str,
) -> Result<Vec<RoutinePublic>, String> {
    let rows: Vec<(
        String,
        String,
        String,
        String,
        String,
        String,
        bool,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
    )> = sqlx::query_as(
        r#"SELECT id, COALESCE(bot_id, ''), name, prompt, cron_expression, timezone, enabled, last_status, last_summary,
                  last_run_at::text, next_run_at::text, webhook_hash, last_error
           FROM assistant_routines
           WHERE user_uuid = $1 AND ($2 = '' OR bot_id = $2)
           ORDER BY name"#,
    )
    .bind(user)
    .bind(bot_id)
    .fetch_all(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .map(|r| RoutinePublic {
            id: r.0,
            bot_id: r.1,
            name: r.2,
            prompt: r.3,
            cron: r.4,
            timezone: r.5,
            enabled: r.6,
            last_status: r.7,
            last_summary: r.8,
            last_run_at: r.9,
            next_run_at: r.10,
            last_error: r.12,
            webhook: !r.11.is_empty(),
        })
        .collect())
}

async fn routine_runs_json(state: &AppState, user: &str, args: &Value) -> Result<Value, String> {
    let id = arg(args, "routine_id");
    let _ = routine_owned(state, user, &id).await?;
    Ok(json!({"ok": true, "runs": runs_of(state, &id).await?}))
}

pub(crate) async fn runs_of(state: &AppState, id: &str) -> Result<Value, String> {
    let rows: Vec<(String, String, String, bool, String, String)> = sqlx::query_as(
        r#"SELECT id, status, summary, notified, trigger_kind, started_at::text
           FROM assistant_routine_runs WHERE routine_id = $1 ORDER BY started_at DESC LIMIT 20"#,
    )
    .bind(id)
    .fetch_all(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(Value::Array(
        rows.into_iter()
            .map(|(id, status, summary, notified, trigger_kind, started_at)| {
                json!({
                    "id": id,
                    "status": status,
                    "summary": summary,
                    "notified": notified,
                    "trigger": trigger_kind,
                    "started_at": started_at,
                })
            })
            .collect(),
    ))
}

async fn routine_upsert_tool(host: &LiveHost, args: &Value) -> Result<Value, String> {
    let draft = RoutineDraft {
        name: arg(args, "name"),
        prompt: arg(args, "prompt"),
        cron: arg(args, "cron"),
        timezone: {
            let tz = arg(args, "timezone");
            if tz.is_empty() { "Europe/Paris".into() } else { tz }
        },
    };
    validate_routine(&draft).map_err(|e| e)?;
    let existing = arg(args, "id");
    let (id, token, updated) = if existing.is_empty() {
        let bot_id = bot_of_thread(&host.state, &host.thread_id).await;
        let dup: Option<(String,)> = sqlx::query_as(
            r#"SELECT id FROM assistant_routines
               WHERE user_uuid = $1 AND workspace_uuid = $2
                 AND bot_id = $3 AND LOWER(TRIM(name)) = LOWER(TRIM($4))
               ORDER BY created_at DESC LIMIT 1"#,
        )
        .bind(&host.user)
        .bind(&host.workspace)
        .bind(&bot_id)
        .bind(draft.name.trim())
        .fetch_optional(&host.state.pool)
        .await
        .ok()
        .flatten();
        if let Some((dup_id,)) = dup {
            update_routine_row(&host.state, &host.user, &dup_id, &draft, false).await?;
            (dup_id, None, true)
        } else {
            let (id, token) = insert_routine(&host.state, &host.user, &host.workspace, &host.thread_id, &draft).await?;
            (id, Some(token), false)
        }
    } else {
        update_routine_row(&host.state, &host.user, &existing, &draft, false).await?;
        (existing, None, true)
    };
    let mut body = json!({"ok": true, "id": id, "name": draft.name, "updated": updated});
    if let Some(token) = token {
        body["webhook_path"] = json!(webhook_path(&token));
    }
    Ok(body)
}

#[derive(Deserialize)]
struct HostGrantBody {
    #[serde(default)]
    node: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    all: bool,
}

async fn grant_host_access(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<HostGrantBody>,
) -> Result<Json<Value>, ApiError> {
    let _id = auth(&state, &headers).await?;
    let reply = crate::host_access::grant(&state, &body.node, &body.path, body.all)
        .await
        .map_err(ApiError::message)?;
    Ok(Json(reply))
}

pub(crate) async fn insert_routine(
    state: &AppState,
    user: &str,
    workspace: &str,
    thread_id: &str,
    draft: &RoutineDraft,
) -> Result<(String, String), String> {
    let id = Uuid::new_v4().to_string();
    let token = new_webhook_token();
    let hash = token_hash(&token);
    let next = devforge_cron::next_run_time(&draft.cron, Some(&draft.timezone));
    let bot_id = bot_of_thread(state, thread_id).await;
    sqlx::query(
        r#"INSERT INTO assistant_routines
           (id, user_uuid, workspace_uuid, thread_id, name, prompt, cron_expression, timezone, webhook_hash, next_run_at, bot_id)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)"#,
    )
    .bind(&id)
    .bind(user)
    .bind(workspace)
    .bind(thread_id)
    .bind(draft.name.trim())
    .bind(draft.prompt.trim())
    .bind(draft.cron.trim())
    .bind(if draft.timezone.trim().is_empty() { "Europe/Paris" } else { draft.timezone.trim() })
    .bind(&hash)
    .bind(next)
    .bind(&bot_id)
    .execute(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok((id, token))
}

pub(crate) async fn update_routine_row(
    state: &AppState,
    user: &str,
    id: &str,
    draft: &RoutineDraft,
    rotate: bool,
) -> Result<Option<String>, String> {
    let _ = routine_owned(state, user, id).await?;
    let token = if rotate { Some(new_webhook_token()) } else { None };
    let hash = token.as_deref().map(token_hash);
    let next = devforge_cron::next_run_time(&draft.cron, Some(&draft.timezone));
    if let Some(hash) = hash {
        sqlx::query(
            r#"UPDATE assistant_routines
               SET name = $3, prompt = $4, cron_expression = $5, timezone = $6, webhook_hash = $7, next_run_at = $8, updated_at = now()
               WHERE id = $1 AND user_uuid = $2"#,
        )
        .bind(id)
        .bind(user)
        .bind(draft.name.trim())
        .bind(draft.prompt.trim())
        .bind(draft.cron.trim())
        .bind(draft.timezone.trim())
        .bind(hash)
        .bind(next)
        .execute(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
    } else {
        sqlx::query(
            r#"UPDATE assistant_routines
               SET name = $3, prompt = $4, cron_expression = $5, timezone = $6, next_run_at = $7, updated_at = now()
               WHERE id = $1 AND user_uuid = $2"#,
        )
        .bind(id)
        .bind(user)
        .bind(draft.name.trim())
        .bind(draft.prompt.trim())
        .bind(draft.cron.trim())
        .bind(draft.timezone.trim())
        .bind(next)
        .execute(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(token)
}

async fn routine_delete_tool(host: &LiveHost, args: &Value) -> Result<Value, String> {
    let id = arg(args, "routine_id");
    delete_routine_row(&host.state, &host.user, &id).await?;
    Ok(json!({"ok": true}))
}

pub(crate) async fn delete_routine_row(state: &AppState, user: &str, id: &str) -> Result<(), String> {
    let _ = routine_owned(state, user, id).await?;
    sqlx::query("DELETE FROM assistant_routine_runs WHERE routine_id = $1")
        .bind(id)
        .execute(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query("DELETE FROM assistant_routines WHERE id = $1 AND user_uuid = $2")
        .bind(id)
        .bind(user)
        .execute(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn assistant_after(rows: &[MsgRow], user_message_id: &str) -> bool {
    let Some(i) = rows.iter().position(|m| m.id == user_message_id) else {
        return false;
    };
    rows[i + 1..].iter().any(|m| m.role == "assistant")
}

async fn workspace_of_thread(state: &AppState, thread_id: &str) -> Result<String, String> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT workspace_uuid FROM assistant_threads WHERE id = $1",
    )
    .bind(thread_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    row.map(|(w,)| w).ok_or_else(|| "Discussion introuvable.".into())
}

/// Consigne du premier tour : le modèle se présente à partir du nom, sans texte figé.
fn intro_instructions(name: &str) -> String {
    format!(
        "C'est l'ouverture du bot « {name} ». Personne n'a encore écrit. \
Présente-toi en une phrase à partir de ce nom, propose deux ou trois idées concrètes \
de ce que tu peux suivre ou automatiser pour ce sujet, et demande ce qu'il veut te confier en premier. \
Si deux ou trois départs évidents existent, ajoute une carte df-card. \
N'appelle aucun outil. Reste bref."
    )
}

/// Une phrase si le modèle ne répond pas. Pas un pavé.
fn intro_fallback(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        "Dis-moi ce que tu veux me confier en premier.".into()
    } else {
        format!("Je suis {name}, dis-moi ce que tu veux me confier en premier.")
    }
}

fn settle_intro(name: &str, raw: &str) -> (String, Value) {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains("Mode sans LLM") || raw.starts_with("[stub LLM]") {
        return (intro_fallback(name), json!([]));
    }
    let (visible, cards) = crate::assistant_live::split_cards(raw);
    if visible.trim().is_empty() {
        (intro_fallback(name), cards)
    } else {
        (visible, cards)
    }
}

async fn compose_intro_reply(
    llm: &dyn devforge_llm::LlmProvider,
    name: &str,
    instructions: &str,
) -> (String, Value) {
    let mut messages = vec![ChatMessage::system(devforge_assistant::system_prompt())];
    let extra = instructions.trim();
    if !extra.is_empty() {
        messages.push(ChatMessage::system(format!("Consignes de ce bot :\n{extra}")));
    }
    messages.push(ChatMessage::system(intro_instructions(name)));
    messages.push(ChatMessage::user("Présente-toi."));
    match llm
        .chat(ChatRequest {
            messages,
            tools: vec![],
            temperature: 0.4,
        })
        .await
    {
        Ok(turn) => settle_intro(name, &turn.content),
        Err(_) => (intro_fallback(name), json!([])),
    }
}

async fn generate_intro(
    state: &AppState,
    user: &str,
    thread_id: &str,
    bot_id: &str,
    payload_json: &str,
) -> Result<(), String> {
    let rows = load_messages(state, thread_id, 8).await.map_err(|e| e.message)?;
    if rows.iter().any(|m| m.role == "assistant") {
        return Ok(());
    }
    let name = serde_json::from_str::<Value>(payload_json)
        .ok()
        .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Assistant".into());
    let (llm, _mode) = state.llm_for_user(user).await;
    let instructions = bot_instructions(state, bot_id).await.unwrap_or_default();
    let (visible, cards) = compose_intro_reply(llm.as_ref(), &name, &instructions).await;
    save_message_rich(state, thread_id, "assistant", &visible, &json!([]), &json!([]), &cards)
        .await
        .map_err(|e| e.message)?;
    touch_thread(state, thread_id, None).await;
    mark_bot_read(state, bot_id).await;
    Ok(())
}

/// Génère la réponse d'un tour déjà enregistré. Le message utilisateur est déjà en base.
async fn generate_for_turn(state: &AppState, turn_id: &str) -> Result<(), String> {
    let row: Option<(String, String, String, String, String, String, String)> = sqlx::query_as(
        r#"SELECT thread_id, user_uuid, bot_id, user_message_id, approval_id, kind, payload_json
           FROM assistant_turns WHERE id = $1"#,
    )
    .bind(turn_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    let Some((thread_id, user, bot_id, user_message_id, approval_id, kind, payload_json)) = row else {
        return Ok(());
    };
    if kind == "decision" {
        return apply_decision(state, &user, &thread_id, &bot_id, &approval_id, &payload_json).await;
    }
    if kind == "intro" {
        return generate_intro(state, &user, &thread_id, &bot_id, &payload_json).await;
    }
    let workspace = workspace_of_thread(state, &thread_id).await?;
    let rows = load_messages(state, &thread_id, 40).await.map_err(|e| e.message)?;
    if assistant_after(&rows, &user_message_id) {
        return Ok(());
    }
    let Some(pos) = rows.iter().position(|m| m.id == user_message_id) else {
        return Err("Message introuvable.".into());
    };
    let spoken = crate::assistant_live::model_user_text(
        &rows[pos].content,
        &crate::assistant_live::attachment_names(&rows[pos].attachments_json),
    );
    let instructions = bot_instructions(state, &bot_id).await.unwrap_or_default();
    let prompt = bot_prompt(state, &user, &bot_id).await;
    let mut messages = history_from_with(&rows[..pos], &instructions, &prompt);
    messages.push(ChatMessage::user(spoken.clone()));
    attach_memory(state, &user, &bot_id, &spoken, &mut messages).await;
    let scope = crate::assistant_apps::load_scope(state, &user, &bot_id).await;
    if let Some(block) = crate::assistant_skills::catalog_block(state, &workspace, &scope).await {
        messages.push(ChatMessage::system(block));
    }
    let policies = load_policies(state, &user).await;
    let host = live_host(
        state,
        &user,
        workspace,
        thread_id.clone(),
        bot_id.clone(),
        0,
        policies,
    )
    .await;
    // Le client n'envoie jamais de modèle : la chaîne du compte est choisie ici.
    let (llm, _mode) = state.llm_for_user(&user).await;
    match Engine::default().run(llm.as_ref(), &host, messages).await {
        Ok(LoopOutcome::Done { reply, traces }) => {
            let (visible, cards) = crate::assistant_live::split_cards(&reply);
            let cards = merge_secret_card(&thread_id, cards);
            save_message_rich(state, &thread_id, "assistant", &visible, &traces_json(&traces), &json!([]), &cards)
                .await
                .map_err(|e| e.message)?;
        }
        Ok(LoopOutcome::Paused { pending, messages, traces }) => {
            persist_pause(state, &user, &thread_id, &pending, &messages, &traces).await?;
            let _ = insert_notice(
                state,
                &user,
                "assistant_decision",
                "Ton accord est nécessaire",
                &clip(&pending.message_fr, 180),
            )
            .await;
        }
        Err(e) => {
            let msg = friendly_llm_error(&e);
            save_message(state, &thread_id, "assistant", &msg, &json!([]))
                .await
                .map_err(|e| e.message)?;
        }
    }
    touch_thread(state, &thread_id, None).await;
    mark_bot_read(state, &bot_id).await;
    Ok(())
}

async fn payload(state: &AppState, idn: &Identity, thread_id: &str) -> Result<Value, ApiError> {
    let thread = require_thread(state, idn, thread_id).await?;
    let messages = load_messages(state, thread_id, 40).await?;
    let routines = load_routine_rows(state, &idn.user, &thread.bot_id).await.map_err(|e| bad(e))?;
    let notices: Vec<(String, String, String, String, Option<String>)> = sqlx::query_as(
        r#"SELECT id, kind, title, body, read_at::text FROM assistant_notices
           WHERE user_uuid = $1 ORDER BY created_at DESC LIMIT 10"#,
    )
    .bind(&idn.user)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::from)?;
    let unread: i64 = notices.iter().filter(|n| n.4.is_none()).count() as i64;
    let bot = bot_card(state, &idn.user, &thread.bot_id).await;
    Ok(json!({
        "thread": {"id": thread.id, "title": thread.title, "bot_id": thread.bot_id},
        "bot": bot,
        "messages": messages.iter().map(message_json).collect::<Vec<_>>(),
        "routines": routines.iter().map(routine_public).collect::<Vec<_>>(),
        "notices": notices.into_iter().map(|(id, kind, title, body, read_at)| json!({
            "id": id, "kind": kind, "title": title, "body": body, "read": read_at.is_some(),
        })).collect::<Vec<_>>(),
        "unread": unread,
        "policies": policies_json(&load_policies(state, &idn.user).await),
        "activity": load_activity(state, thread_id).await,
    }))
}

pub(crate) fn policies_json(policies: &[ToolPolicy]) -> Value {
    let tools = [
        "memory_search",
        "memory_write",
        "memory_forget",
        "list_projects",
        "mcp_list_servers",
        "mcp_list_tools",
        "mcp_call_tool",
        "routine_list",
        "routine_upsert",
        "routine_delete",
        "routine_trigger",
        "run_routine_now",
        "web_search",
        "web_fetch",
        "web_save",
        "run_python",
        "list_deployments",
        "get_deployment_logs",
        "get_container_logs",
        "list_env_vars",
        "upsert_env_var",
        "list_project_domains",
        "trigger_deploy",
        "cancel_deployment",
        "create_project",
        "list_project_files",
        "read_project_file",
        "write_project_file",
        "list_skills",
        "load_skill",
        "install_skill",
        "create_skill",
        "edit_skill",
        "remove_skill",
    ];
    Value::Array(
        tools
            .into_iter()
            .map(|name| {
                let key = format!("local:{name}");
                let over = policies.iter().find(|p| p.key == key);
                json!({
                    "key": key,
                    "tool": name,
                    "requires_approval": requires_approval(name, &json!({}), policies),
                    "override": over.is_some(),
                })
            })
            .chain(policies.iter().filter(|p| !p.key.starts_with("local:")).map(|p| {
                json!({
                    "key": p.key,
                    "tool": p.key,
                    "requires_approval": p.requires_approval,
                    "override": true,
                })
            }))
            .collect(),
    )
}

#[derive(Deserialize)]
struct MessageBody {
    #[serde(default)]
    content: String,
    #[serde(default)]
    attachment_ids: Vec<String>,
}

#[derive(Deserialize)]
struct UploadBody {
    #[serde(default)]
    name: String,
    #[serde(default)]
    mime: String,
    #[serde(default)]
    data_base64: String,
}

#[derive(Deserialize)]
struct DecisionBody {
    decision: String,
}

#[derive(Deserialize)]
struct RoutineBody {
    #[serde(default)]
    name: String,
    #[serde(default)]
    prompt: String,
    #[serde(default)]
    cron: String,
    #[serde(default)]
    timezone: String,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    rotate_webhook: bool,
    #[serde(default)]
    bot_id: String,
}

#[derive(Deserialize, Default)]
struct NewThreadBody {
    #[serde(default)]
    bot_id: String,
}

#[derive(Deserialize)]
struct BotCreateBody {
    name: String,
    #[serde(default)]
    shape: String,
    #[serde(default)]
    color: String,
    #[serde(default)]
    instructions: String,
}

#[derive(Deserialize, Default)]
struct BotPatchBody {
    #[serde(default)]
    name: String,
    #[serde(default)]
    shape: String,
    #[serde(default)]
    color: String,
    #[serde(default)]
    pinned: Option<bool>,
    #[serde(default)]
    instructions: Option<String>,
}

#[derive(Deserialize)]
struct PolicyBody {
    key: String,
    requires_approval: bool,
}

#[derive(Deserialize, Default)]
struct HookBody {
    #[serde(default)]
    note: String,
}

async fn home(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    // Pas de sonde LLM : elle bloquait l'ouverture (jusqu'à 90 s) et le client
    // Android, dont la lecture expire à 45 s. Le modèle est choisi à l'envoi.
    ensure_user_bot(&state, &idn).await?;
    Ok(Json(json!({"data": lobby(&state, &idn).await?})))
}

async fn new_thread(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Option<Json<NewThreadBody>>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    ensure_user_bot(&state, &idn).await?;
    let requested = body.map(|Json(b)| b.bot_id).unwrap_or_default();
    let bot_id = if requested.trim().is_empty() {
        default_bot_id(&state, &idn.user).await?
    } else {
        require_bot(&state, &idn.user, requested.trim()).await?;
        requested.trim().to_string()
    };
    let thread = insert_thread(&state, &idn, &bot_id).await?;
    Ok(Json(json!({"data": payload(&state, &idn, &thread.id).await?})))
}

async fn post_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<MessageBody>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    let thread = require_thread(&state, &idn, &id).await?;
    enqueue_chat(&state, &idn, &thread, &body.content, &body.attachment_ids).await?;
    kick(state.clone());
    Ok(Json(json!({"data": payload(&state, &idn, &thread.id).await?})))
}

async fn decide(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<DecisionBody>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    let decision = body.decision.trim();
    if decision != "approve" && decision != "deny" {
        return Err(bad("Choisis Approuver ou Refuser."));
    }
    let row: Option<(String,)> = sqlx::query_as(
        r#"SELECT thread_id FROM assistant_approvals
           WHERE id = $1 AND user_uuid = $2 AND status = 'pending'"#,
    )
    .bind(&id)
    .bind(&idn.user)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::from)?;
    let Some((thread_id,)) = row else {
        return Err(not_found("Cette demande n'est plus en attente."));
    };
    let thread = require_thread(&state, &idn, &thread_id).await?;
    let existing: Option<(String,)> = sqlx::query_as(
        r#"SELECT id FROM assistant_turns
           WHERE approval_id = $1 AND status IN ('queued', 'running') LIMIT 1"#,
    )
    .bind(&id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::from)?;
    if existing.is_none() {
        insert_turn(
            &state,
            &idn.user,
            &thread,
            "",
            &id,
            "decision",
            &json!({"decision": decision}).to_string(),
        )
        .await?;
    }
    kick(state.clone());
    Ok(Json(json!({"data": payload(&state, &idn, &thread.id).await?})))
}

pub(crate) async fn enqueue_chat(
    state: &AppState,
    idn: &Identity,
    thread: &ThreadRow,
    content: &str,
    attachment_ids: &[String],
) -> Result<String, ApiError> {
    let content = content.trim();
    if content.chars().count() > 8000 {
        return Err(bad("Écris un message (8 000 caractères au plus)."));
    }
    if content.is_empty() && attachment_ids.is_empty() {
        return Err(bad("Écris un message (8 000 caractères au plus)."));
    }
    let files = load_owned_files(state, &idn.user, &thread.id, attachment_ids).await?;
    let prior = load_messages(state, &thread.id, 24).await?;
    let title_source = if content.is_empty() {
        files.first().map(|f| f.1.as_str()).unwrap_or("Fichier")
    } else {
        content
    };
    let title = if thread.title == "Assistant" && prior.iter().all(|m| m.role != "user") {
        Some(clip(title_source, 60))
    } else {
        None
    };
    let attachments = Value::Array(files.iter().map(|(id, name, mime, size)| {
        json!({"id": id, "name": name, "mime": mime, "size_bytes": size})
    }).collect());
    let message_id = save_message_rich(state, &thread.id, "user", content, &json!([]), &attachments, &json!([])).await?;
    for (id, _, _, _) in &files {
        sqlx::query(
            r#"UPDATE assistant_attachments SET message_id = $1
               WHERE id = $2 AND user_uuid = $3 AND thread_id = $4 AND message_id = ''"#,
        )
        .bind(&message_id)
        .bind(id)
        .bind(&idn.user)
        .bind(&thread.id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::from)?;
    }
    touch_thread(state, &thread.id, title.as_deref()).await;
    insert_turn(state, &idn.user, thread, &message_id, "", "chat", "{}").await?;
    Ok(message_id)
}

async fn load_owned_files(
    state: &AppState,
    user: &str,
    thread_id: &str,
    ids: &[String],
) -> Result<Vec<(String, String, String, i64)>, ApiError> {
    let mut out = Vec::new();
    for id in ids {
        let row: Option<(String, String, String, i64)> = sqlx::query_as(
            r#"SELECT id, name, mime, size_bytes FROM assistant_attachments
               WHERE id = $1 AND user_uuid = $2 AND thread_id = $3 AND message_id = ''"#,
        )
        .bind(id)
        .bind(user)
        .bind(thread_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::from)?;
        let Some(row) = row else {
            return Err(bad("Pièce jointe introuvable."));
        };
        out.push(row);
    }
    Ok(out)
}

async fn insert_turn(
    state: &AppState,
    user: &str,
    thread: &ThreadRow,
    user_message_id: &str,
    approval_id: &str,
    kind: &str,
    payload_json: &str,
) -> Result<(), ApiError> {
    let id = Uuid::new_v4().to_string();
    sqlx::query(
        r#"INSERT INTO assistant_turns
           (id, thread_id, user_uuid, bot_id, user_message_id, approval_id, kind, status, payload_json)
           VALUES ($1, $2, $3, $4, $5, $6, $7, 'queued', $8)"#,
    )
    .bind(&id)
    .bind(&thread.id)
    .bind(user)
    .bind(&thread.bot_id)
    .bind(user_message_id)
    .bind(approval_id)
    .bind(kind)
    .bind(payload_json)
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;
    Ok(())
}

fn thread_lock(id: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    static LOCKS: once_cell::sync::Lazy<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
        once_cell::sync::Lazy::new(|| Mutex::new(HashMap::new()));
    let mut map = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    map.entry(id.to_string())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

pub(crate) fn kick(state: AppState) {
    tokio::spawn(async move {
        if let Err(e) = pump(&state).await {
            tracing::warn!(error = %e, "tours de l'assistant");
        }
    });
}

async fn pump(state: &AppState) -> Result<(), String> {
    let _ = sqlx::query(
        r#"UPDATE assistant_turns SET status = 'queued', updated_at = now()
           WHERE status = 'running' AND updated_at < now() - interval '3 minutes'"#,
    )
    .execute(&state.pool)
    .await;
    let rows: Vec<(String, String)> = sqlx::query_as(
        r#"SELECT id, thread_id FROM assistant_turns
           WHERE status = 'queued' ORDER BY created_at ASC LIMIT 16"#,
    )
    .fetch_all(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    let mut groups: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    for (id, thread) in rows {
        groups.entry(thread).or_default().push(id);
    }
    let mut joins = Vec::new();
    for (thread, turns) in groups {
        let state = state.clone();
        joins.push(tokio::spawn(async move {
            let lock = thread_lock(&thread);
            let _guard = lock.lock().await;
            for id in turns {
                let claimed = sqlx::query(
                    r#"UPDATE assistant_turns SET status = 'running', updated_at = now()
                       WHERE id = $1 AND status = 'queued'"#,
                )
                .bind(&id)
                .execute(&state.pool)
                .await;
                let Ok(claimed) = claimed else { continue };
                if claimed.rows_affected() == 0 {
                    continue;
                }
                if let Err(e) = generate_for_turn(&state, &id).await {
                    tracing::warn!(error = %e, turn = %id, "tour assistant");
                    let _ = sqlx::query(
                        r#"UPDATE assistant_turns SET status = 'failed', error = $2, updated_at = now()
                           WHERE id = $1"#,
                    )
                    .bind(&id)
                    .bind(clip(&e, 180))
                    .execute(&state.pool)
                    .await;
                    continue;
                }
                let _ = sqlx::query(
                    "UPDATE assistant_turns SET status = 'done', updated_at = now() WHERE id = $1",
                )
                .bind(&id)
                .execute(&state.pool)
                .await;
            }
        }));
    }
    for join in joins {
        let _ = join.await;
    }
    Ok(())
}

async fn apply_decision(
    state: &AppState,
    user: &str,
    thread_id: &str,
    bot_id: &str,
    approval_id: &str,
    payload_json: &str,
) -> Result<(), String> {
    let decision = serde_json::from_str::<Value>(payload_json)
        .ok()
        .and_then(|v| v.get("decision").and_then(|d| d.as_str()).map(|s| s.to_string()))
        .unwrap_or_default();
    if decision != "approve" && decision != "deny" {
        return Err("Décision inconnue.".into());
    }
    let row: Option<(String, String, String, String, String, String)> = sqlx::query_as(
        r#"SELECT message_id, call_id, tool_name, arguments_json, context_json, message_fr
           FROM assistant_approvals WHERE id = $1 AND user_uuid = $2 AND status = 'pending'"#,
    )
    .bind(approval_id)
    .bind(user)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    let Some((message_id, call_id, tool_name, arguments_json, context_json, _message_fr)) = row else {
        return Ok(());
    };
    let workspace = workspace_of_thread(state, thread_id).await?;
    let approved = decision == "approve";
    let result = if approved {
        let args: Value = serde_json::from_str(&arguments_json).unwrap_or_else(|_| json!({}));
        let policies = load_policies(state, user).await;
        let host = live_host(
            state,
            user,
            workspace.clone(),
            thread_id.to_string(),
            bot_id.to_string(),
            0,
            policies,
        )
        .await;
        host.call(&tool_name, args).await
    } else {
        json!({"ok": false, "denied": true, "error": "Refusé par l'utilisateur."})
    };
    sqlx::query("UPDATE assistant_approvals SET status = $2, resolved_at = now() WHERE id = $1")
        .bind(approval_id)
        .bind(if approved { "approved" } else { "denied" })
        .execute(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
    let closed = json!([{
        "name": tool_name,
        "result": {
            "ok": result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false),
            "decision": decision,
            "summary": if approved { "Action approuvée" } else { "Action refusée" },
        }
    }]);
    sqlx::query("UPDATE assistant_messages SET content = $2, tool_calls_json = $3 WHERE id = $1")
        .bind(&message_id)
        .bind(if approved { "Action approuvée." } else { "Action refusée." })
        .bind(closed.to_string())
        .execute(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
    let (llm, _mode) = state.llm_for_user(user).await;
    if approved {
        let mut messages: Vec<ChatMessage> = serde_json::from_str(&context_json).unwrap_or_default();
        if messages.is_empty() {
            messages.push(ChatMessage::system(bot_prompt(state, user, bot_id).await));
        }
        messages.push(ChatMessage::tool_result(
            call_id,
            tool_name.clone(),
            clip(&redact_json(&result).to_string(), 4000),
        ));
        let policies = load_policies(state, user).await;
        let host = live_host(
            state,
            user,
            workspace,
            thread_id.to_string(),
            bot_id.to_string(),
            0,
            policies,
        )
        .await;
        match Engine::default().run(llm.as_ref(), &host, messages).await {
            Ok(LoopOutcome::Done { reply, traces }) => {
                let (visible, cards) = crate::assistant_live::split_cards(&reply);
                let cards = merge_secret_card(thread_id, cards);
                save_message_rich(state, thread_id, "assistant", &visible, &traces_json(&traces), &json!([]), &cards)
                    .await
                    .map_err(|e| e.message)?;
            }
            Ok(LoopOutcome::Paused { pending, messages, traces }) => {
                persist_pause(state, user, thread_id, &pending, &messages, &traces).await?;
                let _ = insert_notice(
                    state,
                    user,
                    "assistant_decision",
                    "Ton accord est nécessaire",
                    &clip(&pending.message_fr, 180),
                )
                .await;
            }
            Err(e) => {
                save_message(state, thread_id, "assistant", &friendly_llm_error(&e), &json!([]))
                    .await
                    .map_err(|err| err.message)?;
            }
        }
    } else {
        save_message(
            state,
            thread_id,
            "assistant",
            "D'accord, je n'ai pas exécuté cette action.",
            &json!([]),
        )
        .await
        .map_err(|e| e.message)?;
    }
    touch_thread(state, thread_id, None).await;
    mark_bot_read(state, bot_id).await;
    Ok(())
}

async fn load_activity(state: &AppState, thread_id: &str) -> Value {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        r#"SELECT id, status, kind FROM assistant_turns
           WHERE thread_id = $1 AND status IN ('queued', 'running')
           ORDER BY created_at ASC LIMIT 8"#,
    )
    .bind(thread_id)
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    crate::assistant_live::activity_json(&rows)
}

async fn thread_state(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    require_thread(&state, &idn, &id).await?;
    Ok(Json(json!({"data": payload(&state, &idn, &id).await?})))
}

async fn upload_file(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<UploadBody>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    let thread = require_thread(&state, &idn, &id).await?;
    let bytes = crate::assistant_live::decode_file(&body.data_base64).map_err(bad)?;
    let name = crate::assistant_live::clean_file_name(&body.name);
    let mime = crate::assistant_live::clean_mime(&body.mime);
    let file_id = Uuid::new_v4().to_string();
    let path = crate::assistant_live::file_path(&crate::assistant_live::files_root(), &idn.user, &file_id)
        .ok_or_else(|| bad("Fichier refusé."))?;
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(|e| bad(e.to_string()))?;
    }
    tokio::fs::write(&path, &bytes).await.map_err(|e| bad(e.to_string()))?;
    let size = bytes.len() as i64;
    sqlx::query(
        r#"INSERT INTO assistant_attachments
           (id, user_uuid, workspace_uuid, bot_id, thread_id, name, mime, size_bytes)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8)"#,
    )
    .bind(&file_id)
    .bind(&idn.user)
    .bind(&idn.workspace)
    .bind(&thread.bot_id)
    .bind(&thread.id)
    .bind(&name)
    .bind(&mime)
    .bind(size)
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;
    Ok(Json(json!({"data": {"id": file_id, "name": name, "mime": mime, "size_bytes": size}})))
}

async fn download_file(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let idn = auth(&state, &headers).await?;
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT name, mime FROM assistant_attachments WHERE id = $1 AND user_uuid = $2",
    )
    .bind(&id)
    .bind(&idn.user)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::from)?;
    let Some((name, mime)) = row else {
        return Err(not_found("Fichier introuvable."));
    };
    let path = crate::assistant_live::file_path(&crate::assistant_live::files_root(), &idn.user, &id)
        .ok_or_else(|| not_found("Fichier introuvable."))?;
    let bytes = tokio::fs::read(&path).await.map_err(|_| not_found("Fichier introuvable."))?;
    let disposition = format!("inline; filename=\"{}\"", crate::assistant_live::clean_file_name(&name));
    Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .body(Body::from(bytes))
        .map_err(|_| bad("Fichier illisible."))
}

async fn library(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    require_bot(&state, &idn.user, &id).await?;
    let rows: Vec<(String, String, String, i64, String)> = sqlx::query_as(
        r#"SELECT id, name, mime, size_bytes, created_at::text FROM assistant_attachments
           WHERE user_uuid = $1 AND bot_id = $2 ORDER BY created_at DESC LIMIT 100"#,
    )
    .bind(&idn.user)
    .bind(&id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::from)?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|(fid, name, mime, size, created)| {
            json!({"id": fid, "name": name, "mime": mime, "size_bytes": size, "created_at": created})
        })
        .collect();
    Ok(Json(json!({"data": data})))
}

async fn template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    require_bot(&state, &idn.user, &id).await?;
    let bot: Option<(String, String, String)> = sqlx::query_as(
        "SELECT name, shape, color FROM assistant_bots WHERE id = $1 AND user_uuid = $2",
    )
    .bind(&id)
    .bind(&idn.user)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::from)?;
    let Some((name, shape, color)) = bot else {
        return Err(not_found("Bot introuvable."));
    };
    let routines: Vec<(String, String, String, String)> = sqlx::query_as(
        r#"SELECT name, prompt, cron_expression, timezone FROM assistant_routines
           WHERE user_uuid = $1 AND bot_id = $2 ORDER BY created_at ASC"#,
    )
    .bind(&idn.user)
    .bind(&id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::from)?;
    Ok(Json(json!({
        "data": crate::assistant_live::template_body(&name, &shape, &color, &routines)
    })))
}

async fn delete_bot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    delete_bot_owned(&state, &idn, &id).await?;
    Ok(Json(json!({"data": lobby(&state, &idn).await?})))
}

pub(crate) async fn delete_bot_owned(
    state: &AppState,
    idn: &Identity,
    id: &str,
) -> Result<(), ApiError> {
    require_bot(state, &idn.user, id).await?;
    let is_default: (bool,) = sqlx::query_as(
        "SELECT is_default FROM assistant_bots WHERE id = $1 AND user_uuid = $2",
    )
    .bind(&id)
    .bind(&idn.user)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::from)?;
    if is_default.0 {
        return Err(bad("Le bot principal ne peut pas être supprimé."));
    }
    let files: Vec<(String,)> = sqlx::query_as(
        "SELECT id FROM assistant_attachments WHERE user_uuid = $1 AND bot_id = $2",
    )
    .bind(&idn.user)
    .bind(&id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::from)?;
    let root = crate::assistant_live::files_root();
    for (fid,) in &files {
        if let Some(path) = crate::assistant_live::file_path(&root, &idn.user, fid) {
            let _ = tokio::fs::remove_file(path).await;
        }
    }
    sqlx::query("DELETE FROM assistant_attachments WHERE user_uuid = $1 AND bot_id = $2")
        .bind(&idn.user)
        .bind(&id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::from)?;
    let threads: Vec<(String,)> = sqlx::query_as(
        "SELECT id FROM assistant_threads WHERE user_uuid = $1 AND bot_id = $2",
    )
    .bind(&idn.user)
    .bind(&id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::from)?;
    for (tid,) in &threads {
        sqlx::query("DELETE FROM assistant_messages WHERE thread_id = $1")
            .bind(tid)
            .execute(&state.pool)
            .await
            .map_err(ApiError::from)?;
        sqlx::query("DELETE FROM assistant_approvals WHERE thread_id = $1")
            .bind(tid)
            .execute(&state.pool)
            .await
            .map_err(ApiError::from)?;
        sqlx::query("DELETE FROM assistant_turns WHERE thread_id = $1")
            .bind(tid)
            .execute(&state.pool)
            .await
            .map_err(ApiError::from)?;
    }
    sqlx::query(
        r#"DELETE FROM assistant_routine_runs WHERE routine_id IN
           (SELECT id FROM assistant_routines WHERE user_uuid = $1 AND bot_id = $2)"#,
    )
    .bind(&idn.user)
    .bind(&id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;
    sqlx::query("DELETE FROM assistant_routines WHERE user_uuid = $1 AND bot_id = $2")
        .bind(&idn.user)
        .bind(&id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::from)?;
    sqlx::query("DELETE FROM assistant_threads WHERE user_uuid = $1 AND bot_id = $2")
        .bind(&idn.user)
        .bind(&id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::from)?;
    let _ = sqlx::query(
        "UPDATE agent_memories SET deleted_at = now() WHERE agent_uuid = $1 AND deleted_at IS NULL",
    )
    .bind(&id)
    .execute(&state.pool)
    .await;
    sqlx::query("DELETE FROM assistant_bots WHERE id = $1 AND user_uuid = $2")
        .bind(&id)
        .bind(&idn.user)
        .execute(&state.pool)
        .await
        .map_err(ApiError::from)?;
    let left: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM assistant_bots WHERE user_uuid = $1")
        .bind(&idn.user)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::from)?;
    if left.0 == 0 {
        ensure_user_bot(state, idn).await?;
    }
    Ok(())
}

async fn list_routines(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    let rows = load_routine_rows(&state, &idn.user, "").await.map_err(|e| bad(e))?;
    Ok(Json(json!({"data": rows.iter().map(routine_public).collect::<Vec<_>>()})))
}

async fn create_routine(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RoutineBody>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    ensure_user_bot(&state, &idn).await?;
    let thread = if body.bot_id.trim().is_empty() {
        match latest_thread(&state, &idn).await? {
            Some(t) => t,
            None => {
                let bot = default_bot_id(&state, &idn.user).await?;
                insert_thread(&state, &idn, &bot).await?
            }
        }
    } else {
        let bot = body.bot_id.trim();
        require_bot(&state, &idn.user, bot).await?;
        match latest_thread_for_bot(&state, &idn, bot).await? {
            Some(t) => t,
            None => insert_thread(&state, &idn, bot).await?,
        }
    };
    let draft = draft_from(&body)?;
    let (id, token) = insert_routine(&state, &idn.user, &idn.workspace, &thread.id, &draft)
        .await
        .map_err(|e| bad(e))?;
    let base = public_base(&state, &headers).await;
    let path = webhook_path(&token);
    Ok(Json(json!({
        "data": {
            "id": id,
            "webhook_path": path,
            "webhook_url": base.map(|b| format!("{b}{path}")),
        }
    })))
}

fn draft_from(body: &RoutineBody) -> Result<RoutineDraft, ApiError> {
    let tz = if body.timezone.trim().is_empty() {
        "Europe/Paris".into()
    } else {
        body.timezone.trim().to_string()
    };
    let draft = RoutineDraft {
        name: body.name.clone(),
        prompt: body.prompt.clone(),
        cron: body.cron.clone(),
        timezone: tz,
    };
    validate_routine(&draft).map_err(|e| bad(e))?;
    Ok(draft)
}

async fn update_routine(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<RoutineBody>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    let current = routine_owned(&state, &idn.user, &id).await.map_err(|e| not_found(e))?;
    if body.name.trim().is_empty() && body.prompt.trim().is_empty() && body.cron.trim().is_empty() && !body.rotate_webhook {
        if let Some(enabled) = body.enabled {
            sqlx::query("UPDATE assistant_routines SET enabled = $3, updated_at = now() WHERE id = $1 AND user_uuid = $2")
                .bind(&id)
                .bind(&idn.user)
                .bind(enabled)
                .execute(&state.pool)
                .await
                .map_err(ApiError::from)?;
            if enabled {
                let _ = schedule_next(&state, &id, &current.cron, &current.timezone).await;
            }
            return Ok(Json(json!({"data": {"id": id, "enabled": enabled}})));
        }
    }
    let draft = RoutineDraft {
        name: if body.name.trim().is_empty() { current.name } else { body.name.clone() },
        prompt: if body.prompt.trim().is_empty() { current.prompt } else { body.prompt.clone() },
        cron: if body.cron.trim().is_empty() { current.cron } else { body.cron.clone() },
        timezone: if body.timezone.trim().is_empty() { current.timezone } else { body.timezone.clone() },
    };
    validate_routine(&draft).map_err(|e| bad(e))?;
    let token = update_routine_row(&state, &idn.user, &id, &draft, body.rotate_webhook)
        .await
        .map_err(|e| bad(e))?;
    if let Some(enabled) = body.enabled {
        let _ = sqlx::query("UPDATE assistant_routines SET enabled = $3 WHERE id = $1 AND user_uuid = $2")
            .bind(&id)
            .bind(&idn.user)
            .bind(enabled)
            .execute(&state.pool)
            .await;
    }
    let base = public_base(&state, &headers).await;
    let path = token.as_deref().map(webhook_path);
    Ok(Json(json!({
        "data": {
            "id": id,
            "webhook_path": path,
            "webhook_url": path.as_ref().and_then(|p| base.map(|b| format!("{b}{p}"))),
        }
    })))
}

async fn delete_routine(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    delete_routine_row(&state, &idn.user, &id).await.map_err(|e| not_found(e))?;
    Ok(Json(json!({"data": {"ok": true}})))
}

async fn trigger_routine(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    let end = execute_routine(&state, &idn.user, &id, "manual", None, 1)
        .await
        .map_err(|e| bad(e))?;
    let runs = runs_of(&state, &id).await.map_err(|e| bad(e))?;
    Ok(Json(json!({"data": {"status": end.status, "summary": end.summary, "runs": runs}})))
}

async fn list_runs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    routine_owned(&state, &idn.user, &id).await.map_err(|e| not_found(e))?;
    let runs = runs_of(&state, &id).await.map_err(|e| bad(e))?;
    Ok(Json(json!({"data": runs})))
}

async fn list_policies(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    let policies = load_policies(&state, &idn.user).await;
    Ok(Json(json!({"data": policies_json(&policies)})))
}

async fn put_policy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PolicyBody>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    let key = body.key.trim();
    if key.len() > 120 || !key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.' | '-')) || !key.contains(':') {
        return Err(bad("Clé d'accord invalide. Exemple : ha:turn_on ou local:memory_write."));
    }
    sqlx::query(
        r#"INSERT INTO assistant_tool_policies (user_uuid, policy_key, requires_approval)
           VALUES ($1, $2, $3)
           ON CONFLICT (user_uuid, policy_key) DO UPDATE SET requires_approval = $3, updated_at = now()"#,
    )
    .bind(&idn.user)
    .bind(key)
    .bind(body.requires_approval)
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;
    let policies = load_policies(&state, &idn.user).await;
    Ok(Json(json!({"data": policies_json(&policies)})))
}

async fn read_notices(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    sqlx::query("UPDATE assistant_notices SET read_at = now() WHERE user_uuid = $1 AND read_at IS NULL")
        .bind(&idn.user)
        .execute(&state.pool)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!({"data": {"ok": true}})))
}

async fn webhook(
    State(state): State<AppState>,
    Path(token): Path<String>,
    body: Option<Json<HookBody>>,
) -> Result<Json<Value>, ApiError> {
    let hash = token_hash(&token);
    let row: Option<(String, String, bool, bool)> = sqlx::query_as(
        r#"SELECT id, user_uuid, enabled,
                  COALESCE(last_run_at > now() - interval '30 seconds', FALSE)
           FROM assistant_routines WHERE webhook_hash = $1"#,
    )
    .bind(&hash)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::from)?;
    let Some((id, user, enabled, too_soon)) = row else {
        return Err(not_found("Lien de routine introuvable."));
    };
    if !enabled {
        return Err(ApiError {
            status: StatusCode::CONFLICT,
            message: "Cette routine est en pause.".into(),
        });
    }
    if too_soon {
        return Err(ApiError {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: "Cette routine vient de partir. Réessaie dans un instant.".into(),
        });
    }
    let note = body.map(|Json(b)| b.note).unwrap_or_default();
    let note = if note.trim().is_empty() { None } else { Some(note) };
    let end = execute_routine(&state, &user, &id, "webhook", note.as_deref(), 1)
        .await
        .map_err(|e| bad(e))?;
    Ok(Json(json!({"data": {"status": end.status, "summary": end.summary}})))
}

const BOT_SHAPES: &[&str] = &[
    "pebble", "tile", "gem", "spark", "bloom", "heart", "drop", "capsule", "peak", "house",
    "burst", "hex",
];
const BOT_COLORS: &[&str] = &[
    "snow", "cocoa", "red", "orange", "amber", "yellow", "green", "teal", "blue", "violet",
    "pink", "slate",
];
pub(crate) const MAX_BOTS: i64 = 24;
const MAX_INSTRUCTIONS: usize = 4000;

pub(crate) fn clean_bot_instructions(raw: &str) -> Result<String, String> {
    let text = raw.trim();
    if text.chars().count() > MAX_INSTRUCTIONS {
        return Err("Consignes trop longues (4 000 caractères au plus).".into());
    }
    if text.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        return Err("Consignes invalides.".into());
    }
    Ok(text.to_string())
}

pub(crate) fn bot_shape(raw: &str) -> Result<&'static str, String> {
    let s = raw.trim();
    BOT_SHAPES
        .iter()
        .copied()
        .find(|k| *k == s)
        .ok_or_else(|| "Forme inconnue.".into())
}

pub(crate) fn bot_color(raw: &str) -> Result<&'static str, String> {
    let s = raw.trim();
    BOT_COLORS
        .iter()
        .copied()
        .find(|k| *k == s)
        .ok_or_else(|| "Couleur inconnue.".into())
}

pub(crate) fn clean_bot_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    let n = name.chars().count();
    if !(1..=32).contains(&n) || name.chars().any(|c| c.is_control()) {
        return Err("Nom invalide.".into());
    }
    Ok(name.to_string())
}

fn one_line(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    clip(&flat, max)
}

/// Le bot principal, puis l'épinglé, passent devant. Sinon, le plus récemment actif.
fn arrange_bot_indices(pinned: &[bool], activity: &[String]) -> (Option<usize>, Vec<usize>) {
    arrange_bot_indices_with_default(pinned, activity, &vec![false; pinned.len()])
}

fn arrange_bot_indices_with_default(
    pinned: &[bool],
    activity: &[String],
    is_default: &[bool],
) -> (Option<usize>, Vec<usize>) {
    let mut idx: Vec<usize> = (0..pinned.len()).collect();
    idx.sort_by(|a, b| {
        is_default[*b]
            .cmp(&is_default[*a])
            .then_with(|| pinned[*b].cmp(&pinned[*a]))
            .then_with(|| activity[*b].cmp(&activity[*a]))
            .then_with(|| a.cmp(b))
    });
    if idx.is_empty() {
        (None, Vec::new())
    } else {
        let featured = idx[0];
        (Some(featured), idx[1..].to_vec())
    }
}

struct BotQuery {
    id: String,
    name: String,
    shape: String,
    color: String,
    pinned: bool,
    preview: String,
    activity: String,
    unread: bool,
    is_default: bool,
    project_id: String,
    project_name: String,
}

fn bot_json(b: &BotQuery) -> Value {
    json!({
        "id": b.id,
        "name": b.name,
        "shape": b.shape,
        "color": b.color,
        "pinned": b.pinned,
        "unread": b.unread,
        "preview": one_line(&b.preview, 72),
        "updated_at": b.activity,
        "is_default": b.is_default,
        "project_id": if b.project_id.is_empty() { Value::Null } else { json!(b.project_id) },
        "project_name": if b.project_name.is_empty() { Value::Null } else { json!(b.project_name) },
    })
}

async fn load_bot_rows(state: &AppState, user: &str) -> Result<Vec<BotQuery>, ApiError> {
    let rows: Vec<(String, String, String, String, bool, String, String, bool, bool, String, String)> = sqlx::query_as(
        r#"SELECT b.id, b.name, b.shape, b.color, b.pinned,
                  COALESCE((
                    SELECT regexp_replace(m.content, '[[:space:]]+', ' ', 'g')
                    FROM assistant_messages m
                    JOIN assistant_threads t ON t.id = m.thread_id
                    WHERE t.bot_id = b.id
                    ORDER BY m.created_at DESC
                    LIMIT 1
                  ), ''),
                  COALESCE((
                    SELECT to_char(m.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"')
                    FROM assistant_messages m
                    JOIN assistant_threads t ON t.id = m.thread_id
                    WHERE t.bot_id = b.id
                    ORDER BY m.created_at DESC
                    LIMIT 1
                  ), to_char(b.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"')),
                  EXISTS (
                    SELECT 1 FROM assistant_messages m
                    JOIN assistant_threads t ON t.id = m.thread_id
                    WHERE t.bot_id = b.id
                      AND m.role = 'assistant'
                      AND (b.last_read_at IS NULL OR m.created_at > b.last_read_at)
                  ),
                  b.is_default,
                  COALESCE(b.project_id, ''),
                  COALESCE((SELECT p.name FROM projects p WHERE p.uuid = b.project_id), '')
           FROM assistant_bots b
           WHERE b.user_uuid = $1"#,
    )
    .bind(user)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::from)?;
    Ok(rows
        .into_iter()
        .map(|r| BotQuery {
            id: r.0,
            name: r.1,
            shape: r.2,
            color: r.3,
            pinned: r.4,
            preview: r.5,
            activity: r.6,
            unread: r.7,
            is_default: r.8,
            project_id: r.9,
            project_name: r.10,
        })
        .collect())
}

async fn lobby(state: &AppState, idn: &Identity) -> Result<Value, ApiError> {
    let rows = load_bot_rows(state, &idn.user).await?;
    let pinned: Vec<bool> = rows.iter().map(|b| b.pinned).collect();
    let activity: Vec<String> = rows.iter().map(|b| b.activity.clone()).collect();
    let defaults: Vec<bool> = rows.iter().map(|b| b.is_default).collect();
    let (featured_at, rest) = arrange_bot_indices_with_default(&pinned, &activity, &defaults);
    let account: Option<(String, String)> = sqlx::query_as(
        "SELECT COALESCE(name, ''), COALESCE(email, '') FROM users WHERE uuid = $1",
    )
    .bind(&idn.user)
    .fetch_optional(&state.pool)
    .await
    .unwrap_or(None);
    let (name, email) = account.unwrap_or_default();
    Ok(json!({
        "account": {"name": name, "email": email},
        "featured": featured_at.map(|i| bot_json(&rows[i])),
        "bots": rest.into_iter().map(|i| bot_json(&rows[i])).collect::<Vec<_>>(),
    }))
}

async fn bot_card(state: &AppState, user: &str, bot_id: &str) -> Value {
    let rows = load_bot_rows(state, user).await.unwrap_or_default();
    rows.iter()
        .find(|b| b.id == bot_id)
        .map(bot_json)
        .unwrap_or(Value::Null)
}

async fn mark_bot_read(state: &AppState, bot_id: &str) {
    if bot_id.is_empty() {
        return;
    }
    let _ = sqlx::query("UPDATE assistant_bots SET last_read_at = now() WHERE id = $1")
        .bind(bot_id)
        .execute(&state.pool)
        .await;
}

pub(crate) async fn default_bot_id(state: &AppState, user: &str) -> Result<String, ApiError> {
    let row: Option<(String,)> = sqlx::query_as(
        r#"SELECT id FROM assistant_bots
           WHERE user_uuid = $1
           ORDER BY is_default DESC, pinned DESC, created_at ASC
           LIMIT 1"#,
    )
    .bind(user)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::from)?;
    row.map(|(id,)| id)
        .ok_or_else(|| bad("Aucun bot."))
}

pub(crate) async fn require_bot(state: &AppState, user: &str, id: &str) -> Result<(), ApiError> {
    let row: Option<(bool,)> = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM assistant_bots WHERE id = $1 AND user_uuid = $2)",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::from)?;
    if row.map(|(ok,)| ok) != Some(true) {
        return Err(not_found("Bot introuvable."));
    }
    Ok(())
}

async fn insert_bot(
    state: &AppState,
    idn: &Identity,
    name: &str,
    shape: &str,
    color: &str,
    pinned: bool,
    is_default: bool,
) -> Result<String, ApiError> {
    insert_bot_with(state, idn, name, shape, color, pinned, is_default, "").await
}

pub(crate) async fn insert_bot_with(
    state: &AppState,
    idn: &Identity,
    name: &str,
    shape: &str,
    color: &str,
    pinned: bool,
    is_default: bool,
    instructions: &str,
) -> Result<String, ApiError> {
    let id = Uuid::new_v4().to_string();
    sqlx::query(
        r#"INSERT INTO assistant_bots
           (id, user_uuid, workspace_uuid, name, shape, color, pinned, is_default, last_read_at, instructions)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now(), $9)"#,
    )
    .bind(&id)
    .bind(&idn.user)
    .bind(&idn.workspace)
    .bind(name)
    .bind(shape)
    .bind(color)
    .bind(pinned)
    .bind(is_default)
    .bind(instructions)
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;
    Ok(id)
}

pub(crate) async fn ensure_user_bot(state: &AppState, idn: &Identity) -> Result<String, ApiError> {
    let existing: Option<(String,)> = sqlx::query_as(
        r#"SELECT id FROM assistant_bots WHERE user_uuid = $1 AND is_default = TRUE LIMIT 1"#,
    )
    .bind(&idn.user)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::from)?;
    let id = match existing {
        Some((id,)) => id,
        None => {
            insert_bot(state, idn, "DevForge", "pebble", "teal", true, true).await?
        }
    };
    sqlx::query(
        r#"UPDATE assistant_threads SET bot_id = $1
           WHERE user_uuid = $2 AND bot_id = ''"#,
    )
    .bind(&id)
    .bind(&idn.user)
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;
    sqlx::query(
        r#"UPDATE assistant_routines AS r
           SET bot_id = t.bot_id
           FROM assistant_threads AS t
           WHERE r.thread_id = t.id AND r.user_uuid = $1 AND r.bot_id = '' AND t.bot_id <> ''"#,
    )
    .bind(&idn.user)
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;
    let threads: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM assistant_threads WHERE user_uuid = $1 AND bot_id = $2",
    )
    .bind(&idn.user)
    .bind(&id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::from)?;
    if threads.0 == 0 {
        insert_thread(state, idn, &id).await?;
    }
    Ok(id)
}

pub(crate) async fn pin_only(state: &AppState, user: &str, id: &str) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE assistant_bots SET pinned = FALSE, updated_at = now() WHERE user_uuid = $1 AND is_default = FALSE",
    )
    .bind(user)
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;
    sqlx::query(
        "UPDATE assistant_bots SET pinned = TRUE, updated_at = now() WHERE id = $1 AND user_uuid = $2",
    )
    .bind(id)
    .bind(user)
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;
    sqlx::query(
        "UPDATE assistant_bots SET pinned = TRUE, updated_at = now() WHERE user_uuid = $1 AND is_default = TRUE",
    )
    .bind(user)
    .execute(&state.pool)
    .await
    .map_err(ApiError::from)?;
    Ok(())
}

async fn create_bot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<BotCreateBody>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    let name = clean_bot_name(&body.name).map_err(bad)?;
    let shape = if body.shape.trim().is_empty() {
        "pebble"
    } else {
        bot_shape(&body.shape).map_err(bad)?
    };
    let color = if body.color.trim().is_empty() {
        "teal"
    } else {
        bot_color(&body.color).map_err(bad)?
    };
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM assistant_bots WHERE user_uuid = $1")
        .bind(&idn.user)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::from)?;
    if count.0 >= MAX_BOTS {
        return Err(bad("Trop de bots."));
    }
    let instructions = clean_bot_instructions(&body.instructions).map_err(bad)?;
    let first = count.0 == 0;
    let id = insert_bot_with(&state, &idn, &name, shape, color, first, first, &instructions).await?;
    let thread = insert_thread(&state, &idn, &id).await?;
    if queue_intro_turn(&state.pool, &idn.user, &thread.id, &id, &name)
        .await
        .map_err(ApiError::from)?
    {
        kick(state.clone());
    }
    let mut data = lobby(&state, &idn).await?;
    data["opened"] = payload(&state, &idn, &thread.id).await?;
    Ok(Json(json!({"data": data})))
}

/// Premier tour seulement si le fil n'a aucun message (pas le bot rétro-migré).
pub(crate) async fn queue_intro_turn(
    pool: &sqlx::PgPool,
    user: &str,
    thread_id: &str,
    bot_id: &str,
    name: &str,
) -> Result<bool, sqlx::Error> {
    let messages: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM assistant_messages WHERE thread_id = $1")
            .bind(thread_id)
            .fetch_one(pool)
            .await?;
    if messages.0 > 0 {
        return Ok(false);
    }
    let existing: (i64,) = sqlx::query_as(
        r#"SELECT COUNT(*) FROM assistant_turns
           WHERE thread_id = $1 AND kind = 'intro' AND status IN ('queued', 'running', 'done')"#,
    )
    .bind(thread_id)
    .fetch_one(pool)
    .await?;
    if existing.0 > 0 {
        return Ok(false);
    }
    let id = Uuid::new_v4().to_string();
    let payload = json!({"name": name}).to_string();
    sqlx::query(
        r#"INSERT INTO assistant_turns
           (id, thread_id, user_uuid, bot_id, user_message_id, approval_id, kind, status, payload_json)
           VALUES ($1, $2, $3, $4, '', '', 'intro', 'queued', $5)"#,
    )
    .bind(&id)
    .bind(thread_id)
    .bind(user)
    .bind(bot_id)
    .bind(&payload)
    .execute(pool)
    .await?;
    Ok(true)
}

async fn open_bot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    require_bot(&state, &idn.user, &id).await?;
    let thread = match latest_thread_for_bot(&state, &idn, &id).await? {
        Some(t) => t,
        None => insert_thread(&state, &idn, &id).await?,
    };
    mark_bot_read(&state, &id).await;
    Ok(Json(json!({"data": payload(&state, &idn, &thread.id).await?})))
}

async fn open_project_bot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uuid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    ensure_user_bot(&state, &idn).await?;
    let id = crate::assistant_apps::ensure_project_bot(&state, &idn, &uuid).await?;
    let thread = match latest_thread_for_bot(&state, &idn, &id).await? {
        Some(t) => t,
        None => insert_thread(&state, &idn, &id).await?,
    };
    mark_bot_read(&state, &id).await;
    Ok(Json(json!({"data": payload(&state, &idn, &thread.id).await?})))
}

async fn update_bot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<BotPatchBody>,
) -> Result<Json<Value>, ApiError> {
    let idn = auth(&state, &headers).await?;
    require_bot(&state, &idn.user, &id).await?;
    if !body.name.trim().is_empty() {
        let name = clean_bot_name(&body.name).map_err(bad)?;
        sqlx::query("UPDATE assistant_bots SET name = $3, updated_at = now() WHERE id = $1 AND user_uuid = $2")
            .bind(&id)
            .bind(&idn.user)
            .bind(name)
            .execute(&state.pool)
            .await
            .map_err(ApiError::from)?;
    }
    if !body.shape.trim().is_empty() {
        let shape = bot_shape(&body.shape).map_err(bad)?;
        sqlx::query("UPDATE assistant_bots SET shape = $3, updated_at = now() WHERE id = $1 AND user_uuid = $2")
            .bind(&id)
            .bind(&idn.user)
            .bind(shape)
            .execute(&state.pool)
            .await
            .map_err(ApiError::from)?;
    }
    if !body.color.trim().is_empty() {
        let color = bot_color(&body.color).map_err(bad)?;
        sqlx::query("UPDATE assistant_bots SET color = $3, updated_at = now() WHERE id = $1 AND user_uuid = $2")
            .bind(&id)
            .bind(&idn.user)
            .bind(color)
            .execute(&state.pool)
            .await
            .map_err(ApiError::from)?;
    }
    if body.pinned == Some(true) {
        pin_only(&state, &idn.user, &id).await?;
    } else if body.pinned == Some(false) {
        sqlx::query(
            "UPDATE assistant_bots SET pinned = FALSE, updated_at = now() WHERE id = $1 AND user_uuid = $2 AND is_default = FALSE",
        )
        .bind(&id)
        .bind(&idn.user)
        .execute(&state.pool)
        .await
        .map_err(ApiError::from)?;
    }
    if let Some(raw) = body.instructions.as_deref() {
        let instructions = clean_bot_instructions(raw).map_err(bad)?;
        sqlx::query(
            "UPDATE assistant_bots SET instructions = $3, updated_at = now() WHERE id = $1 AND user_uuid = $2",
        )
        .bind(&id)
        .bind(&idn.user)
        .bind(instructions)
        .execute(&state.pool)
        .await
        .map_err(ApiError::from)?;
    }
    Ok(Json(json!({"data": lobby(&state, &idn).await?})))
}

/// Une routine sans prochaine date, ou dont la date est passée, doit partir.
pub fn routine_is_due(next_run_at: Option<&str>, now: chrono::DateTime<chrono::Utc>) -> bool {
    due(next_run_at, now)
}

#[cfg(test)]
mod due_tests {
    use super::{arrange_bot_indices, bot_color, bot_shape, clean_bot_name, one_line, routine_is_due};
    use serde_json::json;

    #[test]
    fn a_routine_without_a_next_run_is_due() {
        assert!(routine_is_due(None, chrono::Utc::now()));
        assert!(!routine_is_due(
            Some("2999-01-01T00:00:00+00:00"),
            chrono::Utc::now()
        ));
    }

    #[test]
    fn the_pinned_bot_is_featured_and_leaves_the_list() {
        let pinned = [false, true, false];
        let activity = [
            "2026-01-03T00:00:00Z".into(),
            "2026-01-01T00:00:00Z".into(),
            "2026-01-02T00:00:00Z".into(),
        ];
        let (featured, rest) = arrange_bot_indices(&pinned, &activity);
        assert_eq!(featured, Some(1));
        assert_eq!(rest, vec![0, 2]);
    }

    #[test]
    fn without_a_pin_the_latest_activity_is_featured() {
        let pinned = [false, false];
        let activity = ["2026-01-01T00:00:00Z".into(), "2026-01-02T00:00:00Z".into()];
        let (featured, rest) = arrange_bot_indices(&pinned, &activity);
        assert_eq!(featured, Some(1));
        assert_eq!(rest, vec![0]);
    }

    #[test]
    fn preview_collapses_to_one_short_line() {
        assert_eq!(one_line("  salut\nle   monde  ", 80), "salut le monde");
        assert!(one_line(&"a".repeat(200), 40).chars().count() <= 41);
    }

    #[test]
    fn shapes_colors_and_names_are_closed() {
        assert!(bot_shape("pebble").is_ok());
        assert!(bot_shape("unknown").is_err());
        assert!(bot_color("teal").is_ok());
        assert!(bot_color("").is_err());
        assert_eq!(clean_bot_name("  Brise  ").unwrap(), "Brise");
        assert!(clean_bot_name("").is_err());
        assert!(clean_bot_name(&"x".repeat(40)).is_err());
    }

    #[tokio::test]
    async fn v1_conversations_attach_to_a_default_bot() {
        let pool = devforge_database::ephemeral_pg().await;
        super::migrate(&pool).await.expect("schéma");
        sqlx::query(
            "INSERT INTO assistant_threads (id, user_uuid, workspace_uuid, title) VALUES ('t1', 'u1', 'w1', 'Bonjour')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO assistant_messages (id, thread_id, role, content) VALUES ('m1', 't1', 'assistant', 'Salut')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO assistant_routines (id, user_uuid, workspace_uuid, thread_id, name, prompt, cron_expression) VALUES ('r1', 'u1', 'w1', 't1', 'Matin', 'dis bonjour', '0 8 * * *')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("DELETE FROM assistant_bots").execute(&pool).await.unwrap();
        sqlx::query("UPDATE assistant_threads SET bot_id = ''").execute(&pool).await.unwrap();
        sqlx::query("UPDATE assistant_routines SET bot_id = ''").execute(&pool).await.unwrap();
        super::migrate(&pool).await.expect("rattachement");

        let bot: (String, String, String, bool, bool, bool) = sqlx::query_as(
            r#"SELECT name, shape, color, pinned, is_default, last_read_at IS NOT NULL
               FROM assistant_bots WHERE user_uuid = 'u1'"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            bot,
            ("DevForge".into(), "pebble".into(), "teal".into(), true, true, true)
        );
        let thread_bot: (String,) =
            sqlx::query_as("SELECT bot_id FROM assistant_threads WHERE id = 't1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        let routine_bot: (String,) =
            sqlx::query_as("SELECT bot_id FROM assistant_routines WHERE id = 'r1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!thread_bot.0.is_empty());
        assert_eq!(routine_bot.0, thread_bot.0);
        let unread: (bool,) = sqlx::query_as(
            r#"SELECT EXISTS (
                 SELECT 1 FROM assistant_messages m
                 JOIN assistant_threads t ON t.id = m.thread_id
                 JOIN assistant_bots b ON b.id = t.bot_id
                 WHERE m.role = 'assistant' AND m.created_at > b.last_read_at
               )"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(!unread.0, "les messages déjà là ne doivent pas devenir non lus");
        super::migrate(&pool).await.unwrap();
        let count: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM assistant_bots WHERE user_uuid = 'u1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(count.0, 1);
        let tables: (i64,) = sqlx::query_as(
            r#"SELECT COUNT(*) FROM information_schema.tables
               WHERE table_name IN ('assistant_turns', 'assistant_attachments')"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(tables.0, 2);
        let cols: (i64,) = sqlx::query_as(
            r#"SELECT COUNT(*) FROM information_schema.columns
               WHERE table_name = 'assistant_messages'
                 AND column_name IN ('attachments_json', 'cards_json')"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(cols.0, 2);
        let intros: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM assistant_turns WHERE kind = 'intro'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(intros.0, 0, "un fil déjà rempli ne reçoit pas d'accueil");
    }

    #[test]
    fn intro_prompt_uses_the_name_and_stays_short_on_failure() {
        let prompt = super::intro_instructions("TAD tesla");
        assert!(prompt.contains("TAD tesla"));
        assert!(prompt.contains("df-card"));
        assert!(!prompt.to_lowercase().contains("mémoire durable"));
        let line = super::intro_fallback("TAD tesla");
        assert_eq!(line.chars().filter(|c| *c == '.').count(), 1);
        assert!(line.contains("TAD tesla"));
        assert!(line.chars().count() < 90);
        let (visible, cards) = super::settle_intro(
            "TAD tesla",
            "Je suis TAD tesla.\n```df-card\n{\"kind\":\"choice\",\"prompt\":\"On commence par quoi ?\",\"options\":[{\"id\":\"prix\",\"label\":\"Le prix\"},{\"id\":\"actu\",\"label\":\"L'actu\"}]}\n```",
        );
        assert!(visible.contains("TAD tesla"));
        assert!(!visible.contains("df-card"));
        assert_eq!(cards[0]["options"][0]["label"], "Le prix");
        let (down, empty) = super::settle_intro("TAD tesla", "[stub LLM] Mode sans LLM actif.");
        assert_eq!(down, super::intro_fallback("TAD tesla"));
        assert!(empty.as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_down_model_still_opens_with_one_sentence() {
        struct Down;
        #[async_trait::async_trait]
        impl devforge_llm::LlmProvider for Down {
            fn name(&self) -> &str {
                "down"
            }
            async fn chat(
                &self,
                _: devforge_llm::ChatRequest,
            ) -> devforge_shared::Result<devforge_llm::AssistantTurn> {
                Err(devforge_shared::DevForgeError::Message("timeout".into()))
            }
        }
        let (text, cards) = super::compose_intro_reply(&Down, "TAD tesla", "").await;
        assert_eq!(text, super::intro_fallback("TAD tesla"));
        assert!(cards.as_array().unwrap().is_empty());
        let scripted = devforge_llm::ScriptedLlmProvider::new(vec![devforge_llm::ScriptedLlmProvider::text(
            "Je suis TAD tesla. Je peux suivre le prix.",
        )]);
        let (text, _) = super::compose_intro_reply(&scripted, "TAD tesla", "").await;
        assert!(text.contains("prix"));
        let seen = scripted.requests();
        let blob = seen[0]
            .messages
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(blob.contains("TAD tesla"));
    }

    #[tokio::test]
    async fn intro_turn_is_queued_only_on_an_empty_thread() {
        let pool = devforge_database::ephemeral_pg().await;
        super::migrate(&pool).await.expect("schéma");
        sqlx::query(
            "INSERT INTO assistant_threads (id, user_uuid, workspace_uuid, title, bot_id) VALUES ('t-old', 'u1', 'w1', 'Assistant', 'b-old')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO assistant_messages (id, thread_id, role, content) VALUES ('m-old', 't-old', 'assistant', 'Déjà là')",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(!super::queue_intro_turn(&pool, "u1", "t-old", "b-old", "Assistant").await.unwrap());
        sqlx::query(
            "INSERT INTO assistant_threads (id, user_uuid, workspace_uuid, title, bot_id) VALUES ('t-new', 'u1', 'w1', 'Assistant', 'b-new')",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(super::queue_intro_turn(&pool, "u1", "t-new", "b-new", "TAD tesla").await.unwrap());
        assert!(!super::queue_intro_turn(&pool, "u1", "t-new", "b-new", "TAD tesla").await.unwrap());
        let row: (String, String) = sqlx::query_as(
            "SELECT kind, status FROM assistant_turns WHERE thread_id = 't-new'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row, ("intro".into(), "queued".into()));
    }

    #[tokio::test]
    async fn due_bot_routine_is_claimed_advanced_and_error_is_stored() {
        let pool = devforge_database::ephemeral_pg().await;
        super::migrate(&pool).await.expect("schéma");
        sqlx::query(
            "INSERT INTO assistant_bots (id, user_uuid, workspace_uuid, name) VALUES ('b-tesla', 'u1', 'w1', 'Tesla')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO assistant_threads (id, user_uuid, workspace_uuid, title, bot_id) VALUES ('t-tesla', 'u1', 'w1', 'Tesla', 'b-tesla')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO assistant_routines
               (id, user_uuid, workspace_uuid, thread_id, name, prompt, cron_expression, timezone, next_run_at, bot_id, enabled)
               VALUES ('r-tesla', 'u1', 'w1', 't-tesla', 'Veille actualités Tesla', 'Dis s''il y a du nouveau.', '0 9 * * *', 'Europe/Paris', now() - interval '50 minutes', 'b-tesla', TRUE)"#,
        )
        .execute(&pool)
        .await
        .unwrap();

        let due = super::due_routine_ids(&pool).await.unwrap();
        assert!(due.iter().any(|id| id == "r-tesla"), "une routine de bot en retard doit être due");
        assert!(super::claim_due_routine(&pool, "r-tesla").await.unwrap());
        assert!(!super::claim_due_routine(&pool, "r-tesla").await.unwrap(), "le bail empêche un second départ");

        super::record_routine_outcome(
            &pool,
            "r-tesla",
            "0 9 * * *",
            "Europe/Paris",
            "failed",
            "Le modèle n'a pas répondu.",
            Some("Le modèle n'a pas répondu."),
        )
        .await
        .unwrap();

        let row: (Option<String>, Option<String>, Option<chrono::DateTime<chrono::Utc>>, Option<chrono::DateTime<chrono::Utc>>) =
            sqlx::query_as(
                "SELECT last_status, last_error, last_run_at, next_run_at FROM assistant_routines WHERE id = 'r-tesla'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(row.0.as_deref(), Some("failed"));
        assert_eq!(row.1.as_deref(), Some("Le modèle n'a pas répondu."));
        assert!(row.2.is_some(), "last_run_at doit être posé même en échec");
        let next = row.3.expect("next_run_at");
        assert!(next > chrono::Utc::now(), "next_run_at doit être avancé");
        let still_due = super::due_routine_ids(&pool).await.unwrap();
        assert!(!still_due.iter().any(|id| id == "r-tesla"));
    }

    #[tokio::test]
    async fn unread_bot_message_is_listed_until_the_bot_is_read() {
        let pool = devforge_database::ephemeral_pg().await;
        super::migrate(&pool).await.expect("schéma");
        sqlx::query(
            "INSERT INTO assistant_bots (id, user_uuid, workspace_uuid, name, last_read_at) VALUES ('b-tesla', 'u1', 'w1', 'Tesla', now() - interval '1 hour')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO assistant_threads (id, user_uuid, workspace_uuid, title, bot_id) VALUES ('t-tesla', 'u1', 'w1', 'Tesla', 'b-tesla')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO assistant_messages (id, thread_id, role, content) VALUES ('m-new', 't-tesla', 'assistant', 'Le prix a baissé.')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO assistant_messages (id, thread_id, role, content) VALUES ('m-quiet', 't-tesla', 'assistant', 'Rien de nouveau depuis la dernière vérification.')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let since = (chrono::Utc::now() - chrono::Duration::hours(2)).to_rfc3339();
        let unread = super::unread_messages_since(&pool, "u1", &since).await;
        assert_eq!(unread.len(), 1);
        assert_eq!(unread[0].bot_name, "Tesla");
        assert_eq!(unread[0].message_id, "m-new");
        sqlx::query("UPDATE assistant_bots SET last_read_at = now() WHERE id = 'b-tesla'")
            .execute(&pool)
            .await
            .unwrap();
        assert!(super::unread_messages_since(&pool, "u1", &since).await.is_empty());
    }

    #[test]
    fn assistant_prompt_carries_the_current_paris_clock() {
        let prompt = devforge_assistant::system_prompt();
        assert!(prompt.contains("Europe/Paris"), "{prompt}");
        assert!(prompt.contains("Heure UTC"), "{prompt}");
        assert!(prompt.contains("last_error"), "{prompt}");
        assert!(prompt.contains("connect_mcp"), "{prompt}");
        assert!(prompt.contains("mcp_list_servers"), "{prompt}");
        let platform = devforge_assistant::system_prompt_for(devforge_assistant::BotScope::Platform, "");
        assert!(platform.contains("bot principal"), "{platform}");
        let app = devforge_assistant::system_prompt_for(devforge_assistant::BotScope::App, "Vigie");
        assert!(app.contains("Vigie"), "{app}");
    }

    #[tokio::test]
    async fn project_id_migration_keeps_existing_bots_and_opens_an_app_bot_once() {
        let pool = devforge_database::ephemeral_pg().await;
        crate::db::migrate(&pool).await.expect("schéma");
        super::migrate(&pool).await.expect("assistant");
        sqlx::query(
            "INSERT INTO assistant_bots (id, user_uuid, workspace_uuid, name, pinned, is_default) VALUES ('b-main', 'u1', 'w1', 'DevForge', TRUE, TRUE)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO assistant_threads (id, user_uuid, workspace_uuid, title, bot_id) VALUES ('t-main', 'u1', 'w1', 'Principal', 'b-main')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO assistant_messages (id, thread_id, role, content) VALUES ('m-keep', 't-main', 'user', 'souviens-toi')",
        )
        .execute(&pool)
        .await
        .unwrap();
        super::migrate(&pool).await.expect("rejeu");
        let kept: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM assistant_messages WHERE id = 'm-keep'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(kept.0, 1);
        let col: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM information_schema.columns WHERE table_name = 'assistant_bots' AND column_name = 'project_id'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(col.0, 1);

        let state = crate::state::AppState::for_tests(pool.clone()).await;
        let now = chrono::Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO projects (uuid, name, slug, status, workspace_uuid, created_at, updated_at) VALUES ('p-vigie', 'Vigie', 'vigie', 'ready', 'w1', $1, $1)",
        )
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();
        let idn = super::identity("u1", "w1");
        let first = crate::assistant_apps::ensure_project_bot(&state, &idn, "p-vigie")
            .await
            .unwrap_or_else(|e| panic!("création: {}", e.message));
        let second = crate::assistant_apps::ensure_project_bot(&state, &idn, "p-vigie")
            .await
            .unwrap_or_else(|e| panic!("idempotent: {}", e.message));
        assert_eq!(first, second);
        let row: (String, String) = sqlx::query_as(
            "SELECT name, COALESCE(project_id, '') FROM assistant_bots WHERE id = $1",
        )
        .bind(&first)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row.0, "Vigie");
        assert_eq!(row.1, "p-vigie");
        let scope = crate::assistant_apps::load_scope(&state, "u1", &first).await;
        assert_eq!(scope.scope, devforge_assistant::BotScope::App);
        let main = crate::assistant_apps::load_scope(&state, "u1", "b-main").await;
        assert_eq!(main.scope, devforge_assistant::BotScope::Platform);
        let names: Vec<_> = crate::assistant_apps::definitions(main.scope)
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert!(names.iter().any(|n| n == "trigger_deploy"));
        assert!(names.iter().any(|n| n == "get_container_logs"));
        assert!(names.iter().any(|n| n == "list_env_vars"));
        let listed = super::list_projects(&state, "w1").await.unwrap();
        assert_eq!(listed["ok"], true);
        let deps = crate::assistant_apps::dispatch(
            &state,
            "w1",
            &main,
            "list_deployments",
            json!({"project_uuid": "p-vigie"}),
        )
        .await
        .expect("outil plateforme");
        assert_eq!(deps["ok"], true);
        let denied = super::delete_bot_owned(&state, &idn, "b-main").await;
        assert!(denied.is_err());
    }
}
