//! Outils MCP de l'assistant personnel.
//!
//! L'identité (utilisateur, workspace) vient toujours de la session MCP, jamais
//! des arguments. Les jetons de webhook, clés LLM et autres secrets ne sortent pas.

use std::time::{Duration, Instant};

use devforge_assistant::{system_prompt, validate_routine, RoutineDraft};
use devforge_memory::{ListReq, MemoryItem};
use devforge_shared::redact::redact_json;
use devforge_shared::ToolDefinition;
use serde_json::{json, Value};

use crate::assistant::{self, Identity};
use crate::state::AppState;

pub const TOOL_NAMES: &[&str] = &[
    "list_assistant_bots",
    "create_assistant_bot",
    "update_assistant_bot",
    "delete_assistant_bot",
    "list_assistant_messages",
    "send_assistant_message",
    "list_assistant_routines",
    "create_assistant_routine",
    "update_assistant_routine",
    "delete_assistant_routine",
    "run_assistant_routine_now",
    "list_assistant_memories",
    "get_assistant_settings",
];

const DEFAULT_WAIT_SECS: u64 = 90;
const MAX_WAIT_SECS: u64 = 180;
const DEFAULT_MESSAGE_LIMIT: i64 = 50;
const MAX_MESSAGE_LIMIT: i64 = 200;
const IDENTITY_ARGS: &[&str] = &[
    "user_uuid",
    "workspace_uuid",
    "caller_user_uuid",
    "caller_workspace_uuid",
];

pub fn is_tool(name: &str) -> bool {
    TOOL_NAMES.contains(&name)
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

pub fn definitions() -> Vec<ToolDefinition> {
    vec![
        def(
            "list_assistant_bots",
            "Liste les bots de l'assistant personnel du compte authentifié (nom, consignes, non-lus, horodatage).",
            obj(json!({}), &[]),
        ),
        def(
            "create_assistant_bot",
            "Crée un bot d'assistant personnel. Déclenche l'accueil initial comme l'interface HTTP.",
            obj(
                json!({
                    "name": { "type": "string", "minLength": 1, "maxLength": 32 },
                    "instructions": { "type": "string", "maxLength": 4000, "description": "Consignes / description du bot" },
                    "description": { "type": "string", "maxLength": 4000, "description": "Alias de instructions" },
                    "shape": { "type": "string", "description": "Forme : pebble, tile, gem, spark, bloom, heart, drop, capsule, peak, house, burst, hex" },
                    "color": { "type": "string", "description": "Couleur : snow, cocoa, red, orange, amber, yellow, green, teal, blue, violet, pink, slate" },
                    "icon": { "type": "string", "description": "Alias de shape" }
                }),
                &["name"],
            ),
        ),
        def(
            "update_assistant_bot",
            "Renomme un bot ou met à jour ses consignes, forme, couleur ou épingle.",
            obj(
                json!({
                    "bot_id": { "type": "string" },
                    "name": { "type": "string", "maxLength": 32 },
                    "instructions": { "type": "string", "maxLength": 4000 },
                    "description": { "type": "string", "maxLength": 4000 },
                    "shape": { "type": "string" },
                    "color": { "type": "string" },
                    "icon": { "type": "string" },
                    "pinned": { "type": "boolean" }
                }),
                &["bot_id"],
            ),
        ),
        def(
            "delete_assistant_bot",
            "Supprime un bot, ses fils, routines et souvenirs associés.",
            obj(json!({ "bot_id": { "type": "string" } }), &["bot_id"]),
        ),
        def(
            "list_assistant_messages",
            "Liste les messages d'un bot (rôle, contenu, statut, traces d'outils sans secrets).",
            obj(
                json!({
                    "bot_id": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
                    "before_id": { "type": "string", "description": "Pagination : messages plus anciens que cet identifiant" }
                }),
                &["bot_id"],
            ),
        ),
        def(
            "send_assistant_message",
            "Envoie un message à un bot. Par défaut attend la réponse (jusqu'à 90 s).",
            obj(
                json!({
                    "bot_id": { "type": "string" },
                    "content": { "type": "string", "minLength": 1, "maxLength": 8000 },
                    "wait_for_reply": { "type": "boolean", "default": true },
                    "timeout_seconds": { "type": "integer", "minimum": 1, "maximum": 180, "default": 90 }
                }),
                &["bot_id", "content"],
            ),
        ),
        def(
            "list_assistant_routines",
            "Liste les routines de l'assistant personnel, éventuellement filtrées par bot.",
            obj(json!({ "bot_id": { "type": "string" } }), &[]),
        ),
        def(
            "create_assistant_routine",
            "Crée une routine pour un bot. Le jeton de webhook n'est jamais renvoyé.",
            obj(
                json!({
                    "bot_id": { "type": "string" },
                    "name": { "type": "string", "maxLength": 80 },
                    "prompt": { "type": "string", "maxLength": 4000 },
                    "cron": { "type": "string", "description": "Expression cron 5 champs, alias schedule" },
                    "schedule": { "type": "string", "description": "Alias de cron" },
                    "timezone": { "type": "string", "default": "Europe/Paris" },
                    "enabled": { "type": "boolean", "default": true }
                }),
                &["bot_id", "name", "prompt"],
            ),
        ),
        def(
            "update_assistant_routine",
            "Met à jour le nom, le prompt, l'horaire ou l'état d'une routine.",
            obj(
                json!({
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "prompt": { "type": "string" },
                    "cron": { "type": "string" },
                    "schedule": { "type": "string" },
                    "timezone": { "type": "string" },
                    "enabled": { "type": "boolean" }
                }),
                &["id"],
            ),
        ),
        def(
            "delete_assistant_routine",
            "Supprime une routine de l'assistant personnel.",
            obj(json!({ "id": { "type": "string" } }), &["id"]),
        ),
        def(
            "run_assistant_routine_now",
            "Déclenche tout de suite une routine et renvoie statut, résumé et erreur éventuelle.",
            obj(
                json!({
                    "id": { "type": "string" },
                    "note": { "type": "string", "maxLength": 500 }
                }),
                &["id"],
            ),
        ),
        def(
            "list_assistant_memories",
            "Liste les souvenirs durables du compte, filtrables par bot ou recherche. Lecture seule.",
            obj(
                json!({
                    "bot_id": { "type": "string" },
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
                }),
                &[],
            ),
        ),
        def(
            "get_assistant_settings",
            "Réglages non secrets de l'assistant : langue, fuseau, routage modèle, fournisseurs disponibles.",
            obj(json!({}), &[]),
        ),
    ]
}

fn s<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
}

fn first_nonempty<'a>(args: &'a Value, keys: &[&str]) -> &'a str {
    for key in keys {
        let v = s(args, key);
        if !v.is_empty() {
            return v;
        }
    }
    ""
}

fn bool_arg(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

fn i64_arg(args: &Value, key: &str) -> Option<i64> {
    args.get(key).and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_u64().map(|n| n as i64))
            .or_else(|| v.as_f64().map(|n| n as i64))
            .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
    })
}

fn strip_identity(args: &Value) -> Value {
    let mut args = args.clone();
    if let Some(obj) = args.as_object_mut() {
        for key in IDENTITY_ARGS {
            obj.remove(*key);
        }
    }
    args
}

fn fail(error: impl Into<String>) -> Value {
    json!({ "ok": false, "error": error.into() })
}

/// Valide les arguments d'un outil. `Ok(())` si l'appel peut partir.
pub fn validate(name: &str, args: &Value) -> Result<(), String> {
    if !args.is_object() && !args.is_null() {
        return Err("arguments doit être un objet".into());
    }
    let args = if args.is_null() { json!({}) } else { args.clone() };
    match name {
        "list_assistant_bots" | "get_assistant_settings" | "list_assistant_routines"
        | "list_assistant_memories" => Ok(()),
        "create_assistant_bot" => {
            assistant::clean_bot_name(s(&args, "name"))?;
            let instructions = first_nonempty(&args, &["instructions", "description"]);
            assistant::clean_bot_instructions(instructions)?;
            let shape = first_nonempty(&args, &["shape", "icon"]);
            if !shape.is_empty() {
                assistant::bot_shape(shape)?;
            }
            let color = s(&args, "color");
            if !color.is_empty() {
                assistant::bot_color(color)?;
            }
            Ok(())
        }
        "update_assistant_bot" => {
            if s(&args, "bot_id").is_empty() {
                return Err("bot_id requis".into());
            }
            let name = s(&args, "name");
            if !name.is_empty() {
                assistant::clean_bot_name(name)?;
            }
            if args.get("instructions").is_some() || args.get("description").is_some() {
                assistant::clean_bot_instructions(first_nonempty(
                    &args,
                    &["instructions", "description"],
                ))?;
            }
            let shape = first_nonempty(&args, &["shape", "icon"]);
            if !shape.is_empty() {
                assistant::bot_shape(shape)?;
            }
            let color = s(&args, "color");
            if !color.is_empty() {
                assistant::bot_color(color)?;
            }
            Ok(())
        }
        "delete_assistant_bot" | "list_assistant_messages" => {
            if s(&args, "bot_id").is_empty() {
                Err("bot_id requis".into())
            } else {
                Ok(())
            }
        }
        "send_assistant_message" => {
            if s(&args, "bot_id").is_empty() {
                return Err("bot_id requis".into());
            }
            let content = s(&args, "content");
            if content.is_empty() {
                return Err("content requis".into());
            }
            if content.chars().count() > 8000 {
                return Err("Écris un message (8 000 caractères au plus).".into());
            }
            if let Some(timeout) = i64_arg(&args, "timeout_seconds") {
                if !(1..=MAX_WAIT_SECS as i64).contains(&timeout) {
                    return Err("timeout_seconds doit être entre 1 et 180".into());
                }
            }
            Ok(())
        }
        "create_assistant_routine" => {
            if s(&args, "bot_id").is_empty() {
                return Err("bot_id requis".into());
            }
            routine_draft(&args, None).map(|_| ())
        }
        "update_assistant_routine" | "delete_assistant_routine" | "run_assistant_routine_now" => {
            if s(&args, "id").is_empty() {
                Err("id requis".into())
            } else {
                Ok(())
            }
        }
        other => Err(format!("outil assistant inconnu : {other}")),
    }
}

fn routine_draft(args: &Value, current: Option<&assistant::RoutinePublic>) -> Result<RoutineDraft, String> {
    let cron = {
        let raw = first_nonempty(args, &["cron", "schedule"]);
        if raw.is_empty() {
            current.map(|r| r.cron.clone()).unwrap_or_default()
        } else {
            raw.to_string()
        }
    };
    let draft = RoutineDraft {
        name: {
            let name = s(args, "name");
            if name.is_empty() {
                current.map(|r| r.name.clone()).unwrap_or_default()
            } else {
                name.to_string()
            }
        },
        prompt: {
            let prompt = s(args, "prompt");
            if prompt.is_empty() {
                current.map(|r| r.prompt.clone()).unwrap_or_default()
            } else {
                prompt.to_string()
            }
        },
        cron,
        timezone: {
            let tz = s(args, "timezone");
            if tz.is_empty() {
                current
                    .map(|r| r.timezone.clone())
                    .unwrap_or_else(|| "Europe/Paris".into())
            } else {
                tz.to_string()
            }
        },
    };
    validate_routine(&draft)?;
    Ok(draft)
}

pub async fn execute(
    state: &AppState,
    user: &str,
    workspace: &str,
    name: &str,
    args: Value,
) -> Result<Value, String> {
    let args = strip_identity(&args);
    validate(name, &args)?;
    let idn = assistant::identity(user, workspace);
    assistant::ensure_user_bot(state, &idn)
        .await
        .map_err(assistant::api_error_message)?;
    let result = match name {
        "list_assistant_bots" => list_bots(state, &idn).await,
        "create_assistant_bot" => create_bot(state, &idn, &args).await,
        "update_assistant_bot" => update_bot(state, &idn, &args).await,
        "delete_assistant_bot" => delete_bot(state, &idn, &args).await,
        "list_assistant_messages" => list_messages(state, &idn, &args).await,
        "send_assistant_message" => send_message(state, &idn, &args).await,
        "list_assistant_routines" => list_routines(state, &idn, &args).await,
        "create_assistant_routine" => create_routine(state, &idn, &args).await,
        "update_assistant_routine" => update_routine(state, &idn, &args).await,
        "delete_assistant_routine" => delete_routine(state, &idn, &args).await,
        "run_assistant_routine_now" => run_routine(state, &idn, &args).await,
        "list_assistant_memories" => list_memories(state, &idn, &args).await,
        "get_assistant_settings" => get_settings(state, &idn).await,
        other => Err(format!("outil assistant inconnu : {other}")),
    }?;
    Ok(redact_json(&result))
}

async fn list_bots(state: &AppState, idn: &Identity) -> Result<Value, String> {
    let rows: Vec<(
        String,
        String,
        String,
        String,
        String,
        bool,
        bool,
        String,
        String,
        i64,
    )> = sqlx::query_as(
        r#"SELECT b.id, b.name, COALESCE(b.instructions, ''), b.shape, b.color, b.pinned, b.is_default,
                  to_char(b.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"'),
                  to_char(b.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"'),
                  (
                    SELECT COUNT(*) FROM assistant_messages m
                    JOIN assistant_threads t ON t.id = m.thread_id
                    WHERE t.bot_id = b.id
                      AND m.role = 'assistant'
                      AND (b.last_read_at IS NULL OR m.created_at > b.last_read_at)
                  )
           FROM assistant_bots b
           WHERE b.user_uuid = $1
           ORDER BY b.pinned DESC, b.updated_at DESC"#,
    )
    .bind(&idn.user)
    .fetch_all(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    let bots: Vec<Value> = rows
        .into_iter()
        .map(
            |(id, name, instructions, shape, color, pinned, is_default, created_at, updated_at, unread)| {
                json!({
                    "id": id,
                    "name": name,
                    "instructions": instructions,
                    "system": system_prompt(),
                    "shape": shape,
                    "color": color,
                    "pinned": pinned,
                    "is_default": is_default,
                    "unread": unread,
                    "unread_count": unread,
                    "created_at": created_at,
                    "updated_at": updated_at,
                })
            },
        )
        .collect();
    Ok(json!({ "ok": true, "bots": bots }))
}

async fn create_bot(state: &AppState, idn: &Identity, args: &Value) -> Result<Value, String> {
    let name = assistant::clean_bot_name(s(args, "name"))?;
    let instructions =
        assistant::clean_bot_instructions(first_nonempty(args, &["instructions", "description"]))?;
    let shape = {
        let raw = first_nonempty(args, &["shape", "icon"]);
        if raw.is_empty() {
            "pebble"
        } else {
            assistant::bot_shape(raw)?
        }
    };
    let color = {
        let raw = s(args, "color");
        if raw.is_empty() {
            "teal"
        } else {
            assistant::bot_color(raw)?
        }
    };
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM assistant_bots WHERE user_uuid = $1")
        .bind(&idn.user)
        .fetch_one(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
    if count.0 >= assistant::MAX_BOTS {
        return Ok(fail("Trop de bots."));
    }
    let first = count.0 == 0;
    let id = assistant::insert_bot_with(
        state,
        idn,
        &name,
        shape,
        color,
        first,
        first,
        &instructions,
    )
    .await
    .map_err(assistant::api_error_message)?;
    let thread = assistant::insert_thread(state, idn, &id)
        .await
        .map_err(assistant::api_error_message)?;
    let intro = assistant::queue_intro_turn(&state.pool, &idn.user, &thread.id, &id, &name)
        .await
        .map_err(|e| e.to_string())?;
    if intro {
        assistant::kick(state.clone());
    }
    Ok(json!({
        "ok": true,
        "bot": {
            "id": id,
            "name": name,
            "instructions": instructions,
            "shape": shape,
            "color": color,
            "thread_id": thread.id,
            "intro_queued": intro,
        }
    }))
}

async fn update_bot(state: &AppState, idn: &Identity, args: &Value) -> Result<Value, String> {
    let id = s(args, "bot_id");
    assistant::require_bot(state, &idn.user, id)
        .await
        .map_err(assistant::api_error_message)?;
    let name = s(args, "name");
    if !name.is_empty() {
        let name = assistant::clean_bot_name(name)?;
        sqlx::query(
            "UPDATE assistant_bots SET name = $3, updated_at = now() WHERE id = $1 AND user_uuid = $2",
        )
        .bind(id)
        .bind(&idn.user)
        .bind(name)
        .execute(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
    }
    if args.get("instructions").is_some() || args.get("description").is_some() {
        let instructions = assistant::clean_bot_instructions(first_nonempty(
            args,
            &["instructions", "description"],
        ))?;
        sqlx::query(
            "UPDATE assistant_bots SET instructions = $3, updated_at = now() WHERE id = $1 AND user_uuid = $2",
        )
        .bind(id)
        .bind(&idn.user)
        .bind(instructions)
        .execute(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
    }
    let shape = first_nonempty(args, &["shape", "icon"]);
    if !shape.is_empty() {
        let shape = assistant::bot_shape(shape)?;
        sqlx::query(
            "UPDATE assistant_bots SET shape = $3, updated_at = now() WHERE id = $1 AND user_uuid = $2",
        )
        .bind(id)
        .bind(&idn.user)
        .bind(shape)
        .execute(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
    }
    let color = s(args, "color");
    if !color.is_empty() {
        let color = assistant::bot_color(color)?;
        sqlx::query(
            "UPDATE assistant_bots SET color = $3, updated_at = now() WHERE id = $1 AND user_uuid = $2",
        )
        .bind(id)
        .bind(&idn.user)
        .bind(color)
        .execute(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
    }
    if let Some(pinned) = args.get("pinned").and_then(|v| v.as_bool()) {
        if pinned {
            assistant::pin_only(state, &idn.user, id)
                .await
                .map_err(assistant::api_error_message)?;
        } else {
            sqlx::query(
                "UPDATE assistant_bots SET pinned = FALSE, updated_at = now() WHERE id = $1 AND user_uuid = $2",
            )
            .bind(id)
            .bind(&idn.user)
            .execute(&state.pool)
            .await
            .map_err(|e| e.to_string())?;
        }
    }
    let listed = list_bots(state, idn).await?;
    let bot = listed
        .get("bots")
        .and_then(|v| v.as_array())
        .and_then(|bots| bots.iter().find(|b| b.get("id").and_then(|v| v.as_str()) == Some(id)))
        .cloned()
        .unwrap_or(Value::Null);
    Ok(json!({ "ok": true, "bot": bot }))
}

async fn delete_bot(state: &AppState, idn: &Identity, args: &Value) -> Result<Value, String> {
    let id = s(args, "bot_id").to_string();
    assistant::delete_bot_owned(state, idn, &id)
        .await
        .map_err(assistant::api_error_message)?;
    Ok(json!({ "ok": true, "deleted": id }))
}

async fn thread_for_bot(
    state: &AppState,
    idn: &Identity,
    bot_id: &str,
) -> Result<assistant::ThreadRow, String> {
    assistant::require_bot(state, &idn.user, bot_id)
        .await
        .map_err(assistant::api_error_message)?;
    match assistant::latest_thread_for_bot(state, idn, bot_id)
        .await
        .map_err(assistant::api_error_message)?
    {
        Some(thread) => Ok(thread),
        None => assistant::insert_thread(state, idn, bot_id)
            .await
            .map_err(assistant::api_error_message),
    }
}

async fn list_messages(state: &AppState, idn: &Identity, args: &Value) -> Result<Value, String> {
    let bot_id = s(args, "bot_id");
    let thread = thread_for_bot(state, idn, bot_id).await?;
    let limit = i64_arg(args, "limit")
        .unwrap_or(DEFAULT_MESSAGE_LIMIT)
        .clamp(1, MAX_MESSAGE_LIMIT);
    let before = s(args, "before_id");
    let rows = if before.is_empty() {
        assistant::load_messages(state, &thread.id, limit)
            .await
            .map_err(assistant::api_error_message)?
    } else {
        load_messages_before(state, &thread.id, before, limit).await?
    };
    let turns: Vec<(String, String, String)> = sqlx::query_as(
        r#"SELECT user_message_id, status, error FROM assistant_turns
           WHERE thread_id = $1 AND user_message_id <> ''"#,
    )
    .bind(&thread.id)
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    let messages: Vec<Value> = rows
        .iter()
        .map(|m| {
            let mut item = assistant::message_json(m);
            if let Some((_, status, error)) = turns.iter().find(|(id, _, _)| id == &m.id) {
                item["status"] = json!(status);
                if !error.is_empty() {
                    item["error"] = json!(error);
                }
            }
            item
        })
        .collect();
    Ok(json!({
        "ok": true,
        "bot_id": bot_id,
        "thread_id": thread.id,
        "messages": messages,
    }))
}

async fn load_messages_before(
    state: &AppState,
    thread_id: &str,
    before_id: &str,
    limit: i64,
) -> Result<Vec<assistant::MsgRow>, String> {
    let pivot: Option<(String,)> = sqlx::query_as(
        "SELECT created_at::text FROM assistant_messages WHERE id = $1 AND thread_id = $2",
    )
    .bind(before_id)
    .bind(thread_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    let Some((created_at,)) = pivot else {
        return Err("before_id introuvable dans ce fil.".into());
    };
    let rows: Vec<(String, String, String, String, String, String, String)> = sqlx::query_as(
        r#"SELECT id, role, content, tool_calls_json,
                  COALESCE(attachments_json, '[]'), COALESCE(cards_json, '[]'), created_at::text
           FROM (
             SELECT id, role, content, tool_calls_json, attachments_json, cards_json, created_at
             FROM assistant_messages
             WHERE thread_id = $1 AND created_at < $2::timestamptz
             ORDER BY created_at DESC LIMIT $3
           ) recent ORDER BY created_at ASC"#,
    )
    .bind(thread_id)
    .bind(&created_at)
    .bind(limit)
    .fetch_all(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .map(
            |(id, role, content, tool_calls_json, attachments_json, cards_json, created_at)| {
                assistant::MsgRow {
                    id,
                    role,
                    content,
                    tool_calls_json,
                    attachments_json,
                    cards_json,
                    created_at,
                }
            },
        )
        .collect())
}

async fn send_message(state: &AppState, idn: &Identity, args: &Value) -> Result<Value, String> {
    let bot_id = s(args, "bot_id");
    let content = s(args, "content");
    let wait = bool_arg(args, "wait_for_reply", true);
    let timeout = i64_arg(args, "timeout_seconds")
        .unwrap_or(DEFAULT_WAIT_SECS as i64)
        .clamp(1, MAX_WAIT_SECS as i64) as u64;
    let thread = thread_for_bot(state, idn, bot_id).await?;
    let user_message_id = assistant::enqueue_chat(state, idn, &thread, content, &[])
        .await
        .map_err(assistant::api_error_message)?;
    assistant::kick(state.clone());
    if !wait {
        return Ok(json!({
            "ok": true,
            "queued": true,
            "bot_id": bot_id,
            "thread_id": thread.id,
            "user_message_id": user_message_id,
        }));
    }
    wait_for_reply(state, &thread.id, &user_message_id, timeout, bot_id).await
}

async fn wait_for_reply(
    state: &AppState,
    thread_id: &str,
    user_message_id: &str,
    timeout_secs: u64,
    bot_id: &str,
) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        let turn: Option<(String, String)> = sqlx::query_as(
            r#"SELECT status, error FROM assistant_turns
               WHERE thread_id = $1 AND user_message_id = $2
               ORDER BY created_at DESC LIMIT 1"#,
        )
        .bind(thread_id)
        .bind(user_message_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
        let rows = assistant::load_messages(state, thread_id, 80)
            .await
            .map_err(assistant::api_error_message)?;
        let reply = reply_after(&rows, user_message_id);
        let status = turn.as_ref().map(|(s, _)| s.as_str()).unwrap_or("");
        if let Some(reply) = reply {
            return Ok(json!({
                "ok": status != "failed",
                "queued": false,
                "bot_id": bot_id,
                "thread_id": thread_id,
                "user_message_id": user_message_id,
                "assistant_message_id": reply.id,
                "reply": reply.content,
                "status": if status.is_empty() { "done" } else { status },
                "error": turn.as_ref().map(|(_, e)| e.as_str()).filter(|e| !e.is_empty()),
                "tool_calls": assistant::message_json(reply).get("tool_calls").cloned().unwrap_or(json!([])),
            }));
        }
        if status == "failed" {
            return Ok(json!({
                "ok": false,
                "queued": false,
                "bot_id": bot_id,
                "thread_id": thread_id,
                "user_message_id": user_message_id,
                "status": "failed",
                "error": turn.map(|(_, e)| e).unwrap_or_else(|| "échec du tour".into()),
            }));
        }
        if Instant::now() >= deadline {
            return Ok(json!({
                "ok": false,
                "queued": true,
                "timeout": true,
                "bot_id": bot_id,
                "thread_id": thread_id,
                "user_message_id": user_message_id,
                "status": if status.is_empty() { "queued" } else { status },
                "error": format!("délai de {timeout_secs}s dépassé avant la réponse"),
            }));
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

fn reply_after<'a>(rows: &'a [assistant::MsgRow], user_message_id: &str) -> Option<&'a assistant::MsgRow> {
    let pos = rows.iter().position(|m| m.id == user_message_id)?;
    rows[pos + 1..].iter().find(|m| m.role == "assistant")
}

async fn list_routines(state: &AppState, idn: &Identity, args: &Value) -> Result<Value, String> {
    let bot_id = s(args, "bot_id");
    if !bot_id.is_empty() {
        assistant::require_bot(state, &idn.user, bot_id)
            .await
            .map_err(assistant::api_error_message)?;
    }
    let rows = assistant::load_routine_rows(state, &idn.user, bot_id).await?;
    Ok(json!({
        "ok": true,
        "routines": rows.iter().map(assistant::routine_public).collect::<Vec<_>>(),
    }))
}

async fn create_routine(state: &AppState, idn: &Identity, args: &Value) -> Result<Value, String> {
    let bot_id = s(args, "bot_id");
    let thread = thread_for_bot(state, idn, bot_id).await?;
    let draft = routine_draft(args, None)?;
    let (id, _token) =
        assistant::insert_routine(state, &idn.user, &idn.workspace, &thread.id, &draft).await?;
    if args.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
        sqlx::query(
            "UPDATE assistant_routines SET enabled = FALSE, updated_at = now() WHERE id = $1 AND user_uuid = $2",
        )
        .bind(&id)
        .bind(&idn.user)
        .execute(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
    }
    let rows = assistant::load_routine_rows(state, &idn.user, bot_id).await?;
    let routine = rows
        .iter()
        .find(|r| r.id == id)
        .map(assistant::routine_public)
        .unwrap_or(json!({ "id": id }));
    Ok(json!({
        "ok": true,
        "routine": routine,
        "webhook_configured": true,
    }))
}

async fn current_routine(
    state: &AppState,
    user: &str,
    id: &str,
) -> Result<assistant::RoutinePublic, String> {
    let _ = assistant::routine_owned(state, user, id).await?;
    assistant::load_routine_rows(state, user, "")
        .await?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| "Routine introuvable.".into())
}

async fn update_routine(state: &AppState, idn: &Identity, args: &Value) -> Result<Value, String> {
    let id = s(args, "id");
    let current = current_routine(state, &idn.user, id).await?;
    let only_enabled = s(args, "name").is_empty()
        && s(args, "prompt").is_empty()
        && first_nonempty(args, &["cron", "schedule"]).is_empty()
        && s(args, "timezone").is_empty()
        && args.get("enabled").is_some();
    if !only_enabled {
        let draft = routine_draft(args, Some(&current))?;
        assistant::update_routine_row(state, &idn.user, id, &draft, false).await?;
    }
    if let Some(enabled) = args.get("enabled").and_then(|v| v.as_bool()) {
        sqlx::query(
            "UPDATE assistant_routines SET enabled = $3, updated_at = now() WHERE id = $1 AND user_uuid = $2",
        )
        .bind(id)
        .bind(&idn.user)
        .bind(enabled)
        .execute(&state.pool)
        .await
        .map_err(|e| e.to_string())?;
        if enabled {
            let latest = current_routine(state, &idn.user, id).await?;
            let _ = assistant::schedule_next(state, id, &latest.cron, &latest.timezone).await;
        }
    }
    let routine = current_routine(state, &idn.user, id).await?;
    Ok(json!({ "ok": true, "routine": assistant::routine_public(&routine) }))
}

async fn delete_routine(state: &AppState, idn: &Identity, args: &Value) -> Result<Value, String> {
    let id = s(args, "id");
    assistant::delete_routine_row(state, &idn.user, id).await?;
    Ok(json!({ "ok": true, "deleted": id }))
}

async fn run_routine(state: &AppState, idn: &Identity, args: &Value) -> Result<Value, String> {
    let id = s(args, "id");
    let note = s(args, "note");
    let note = if note.is_empty() { None } else { Some(note) };
    let end = assistant::execute_routine(state, &idn.user, id, "manual", note, 1).await?;
    let runs = assistant::runs_of(state, id).await?;
    let routine = current_routine(state, &idn.user, id).await.ok();
    Ok(json!({
        "ok": end.status == "ok" || end.status == "needs_decision",
        "id": id,
        "status": end.status,
        "summary": end.summary,
        "error": end.error.or_else(|| routine.as_ref().and_then(|r| r.last_error.clone())),
        "result": end.summary,
        "runs": runs,
    }))
}

fn memory_json(item: &MemoryItem) -> Value {
    let mut v = devforge_agent::memory_item_json(item);
    if let Some(agent) = item.scope.agent_id() {
        v["bot_id"] = json!(agent);
    }
    v
}

async fn list_memories(state: &AppState, idn: &Identity, args: &Value) -> Result<Value, String> {
    let bot_id = s(args, "bot_id");
    if !bot_id.is_empty() {
        assistant::require_bot(state, &idn.user, bot_id)
            .await
            .map_err(assistant::api_error_message)?;
    }
    let Some(store) = state.registry.memory() else {
        return Ok(fail("mémoire indisponible"));
    };
    let limit = i64_arg(args, "limit").unwrap_or(20).clamp(1, 50) as usize;
    let query = s(args, "query");
    let req = ListReq {
        query: if query.is_empty() {
            None
        } else {
            Some(query.to_string())
        },
        limit,
        ..ListReq::default()
    };
    let items = store
        .list(&idn.user, &req)
        .await
        .map_err(|e| e.to_string())?;
    let memories: Vec<Value> = items
        .iter()
        .filter(|item| memory_visible(item, bot_id))
        .map(memory_json)
        .collect();
    Ok(json!({ "ok": true, "memories": memories }))
}

fn memory_visible(item: &MemoryItem, bot_id: &str) -> bool {
    if bot_id.is_empty() {
        return true;
    }
    match item.scope.agent_id() {
        Some(agent) => agent == bot_id,
        None => true,
    }
}

async fn get_settings(state: &AppState, idn: &Identity) -> Result<Value, String> {
    let mode = state.llm_mode_cached(&idn.user).await;
    let providers: Vec<(String, String, String, String, i64, i64, i64, i64)> = sqlx::query_as(
        r#"SELECT id, name, provider, model,
                  enabled::bigint,
                  COALESCE(healthy, 1)::bigint,
                  priority::bigint,
                  (CASE WHEN COALESCE(api_key, '') = '' THEN 0 ELSE 1 END)::bigint
           FROM llm_providers WHERE user_uuid = $1
           ORDER BY priority ASC, name ASC"#,
    )
    .bind(&idn.user)
    .fetch_all(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    let bots: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM assistant_bots WHERE user_uuid = $1")
        .bind(&idn.user)
        .fetch_one(&state.pool)
        .await
        .unwrap_or((0,));
    let policies = assistant::policies_json(&assistant::load_policies(state, &idn.user).await);
    Ok(json!({
        "ok": true,
        "language": "fr",
        "timezone": "Europe/Paris",
        "llm_mode": mode,
        "bots": bots.0,
        "providers": providers.into_iter().map(|(id, name, provider, model, enabled, healthy, priority, has_key)| {
            json!({
                "id": id,
                "name": name,
                "provider": provider,
                "model": model,
                "enabled": enabled != 0,
                "healthy": healthy != 0,
                "priority": priority,
                "has_api_key": has_key != 0,
                "available": enabled != 0 && healthy != 0,
            })
        }).collect::<Vec<_>>(),
        "policies": policies,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advertised_names_are_prefixed_and_unique() {
        let defs = definitions();
        let names: Vec<_> = defs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, TOOL_NAMES);
        for name in TOOL_NAMES {
            assert!(name.contains("assistant"), "{name}");
            assert!(!matches!(
                *name,
                "list_routines" | "create_routine" | "delete_routine" | "list_agent_messages"
            ));
        }
    }

    #[test]
    fn validation_rejects_missing_and_invalid_fields() {
        assert!(validate("create_assistant_bot", &json!({})).is_err());
        assert!(validate("create_assistant_bot", &json!({"name": ""})).is_err());
        assert!(validate("create_assistant_bot", &json!({"name": "Nova", "shape": "nope"})).is_err());
        assert!(validate("create_assistant_bot", &json!({"name": "Nova"})).is_ok());
        assert!(validate("send_assistant_message", &json!({"bot_id": "b"})).is_err());
        assert!(validate(
            "send_assistant_message",
            &json!({"bot_id": "b", "content": "salut", "timeout_seconds": 0})
        )
        .is_err());
        assert!(validate(
            "create_assistant_routine",
            &json!({"bot_id": "b", "name": "Veille", "prompt": "Dis-moi si ça bloque.", "cron": "0 8 * * *"})
        )
        .is_ok());
        assert!(validate(
            "create_assistant_routine",
            &json!({"bot_id": "b", "name": "Veille", "prompt": "Dis-moi si ça bloque.", "schedule": "* * * * *"})
        )
        .is_err());
        assert!(validate("update_assistant_routine", &json!({})).is_err());
        assert!(validate("list_assistant_messages", &json!({})).is_err());
    }

    #[test]
    fn identity_arguments_are_stripped() {
        let cleaned = strip_identity(&json!({
            "bot_id": "b1",
            "user_uuid": "attacker",
            "workspace_uuid": "other"
        }));
        assert_eq!(cleaned["bot_id"], "b1");
        assert!(cleaned.get("user_uuid").is_none());
        assert!(cleaned.get("workspace_uuid").is_none());
    }
}
