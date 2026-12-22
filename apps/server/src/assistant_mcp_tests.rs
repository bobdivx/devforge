//! Tests MCP de l'assistant personnel : tools/list, validation, exécution, isolation, secrets.

use serde_json::{json, Value};

const WRITE: &[&str] = &["read", "write"];

async fn setup() -> (crate::state::AppState, String, String, String, String) {
    let pool = devforge_database::ephemeral_pg().await;
    let state = crate::state::AppState::for_tests(pool).await;
    let user_a = "user-a";
    let user_b = "user-b";
    let ws_a = "ws-a";
    let ws_b = "ws-b";
    seed_user(&state, user_a, "a@example.com", ws_a).await;
    seed_user(&state, user_b, "b@example.com", ws_b).await;
    (state, user_a.into(), user_b.into(), ws_a.into(), ws_b.into())
}

async fn seed_user(state: &crate::state::AppState, uuid: &str, email: &str, workspace: &str) {
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO users (uuid, email, name, password_hash, role, created_at, updated_at) VALUES ($1, $2, $3, '', 'user', $4, $4)",
    )
    .bind(uuid)
    .bind(email)
    .bind(uuid)
    .bind(&now)
    .execute(&state.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO teams (uuid, name, slug, show_boarding, plan, created_at, updated_at) VALUES ($1, $2, $3, 0, 'free', $4, $4)",
    )
    .bind(workspace)
    .bind(workspace)
    .bind(workspace)
    .bind(&now)
    .execute(&state.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO team_members (team_uuid, user_uuid, role, created_at) VALUES ($1, $2, 'owner', $3)",
    )
    .bind(workspace)
    .bind(uuid)
    .bind(&now)
    .execute(&state.pool)
    .await
    .unwrap();
}

async fn rpc(
    state: &crate::state::AppState,
    user: &str,
    workspace: &str,
    method: &str,
    params: Value,
) -> Value {
    crate::mcp_routes::mcp_handle_one(
        state,
        user,
        &WRITE.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        workspace,
        "http://localhost",
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        }),
    )
    .await
    .expect("réponse JSON-RPC")
}

fn tool_json(resp: &Value) -> Value {
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("{}");
    serde_json::from_str(text).unwrap_or(Value::Null)
}

async fn call(
    state: &crate::state::AppState,
    user: &str,
    workspace: &str,
    name: &str,
    arguments: Value,
) -> (Value, bool) {
    let resp = rpc(
        state,
        user,
        workspace,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    )
    .await;
    let is_error = resp["result"]["isError"].as_bool().unwrap_or(false);
    (tool_json(&resp), is_error)
}

#[tokio::test]
async fn tools_list_includes_assistant_tools_and_keeps_legacy_names() {
    let (state, user, _, ws, _) = setup().await;
    let resp = rpc(&state, &user, &ws, "tools/list", json!({})).await;
    let tools = resp["result"]["tools"].as_array().cloned().unwrap_or_default();
    let names: Vec<String> = tools
        .iter()
        .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(str::to_string))
        .collect();
    for expected in crate::assistant_mcp::TOOL_NAMES {
        assert!(names.iter().any(|n| n == expected), "manquant {expected}");
        let tool = tools.iter().find(|t| t["name"] == *expected).unwrap();
        assert!(tool.get("inputSchema").is_some(), "{expected} sans schéma");
    }
    for legacy in [
        "list_routines",
        "create_routine",
        "delete_routine",
        "list_agent_messages",
        "list_projects",
    ] {
        assert!(names.iter().any(|n| n == legacy), "outil historique perdu : {legacy}");
    }
}

#[tokio::test]
async fn invalid_arguments_are_rejected_before_side_effects() {
    let (state, user, _, ws, _) = setup().await;
    let (body, is_error) = call(
        &state,
        &user,
        &ws,
        "create_assistant_bot",
        json!({ "name": "" }),
    )
    .await;
    assert!(is_error, "{body}");
    let (listed, _) = call(&state, &user, &ws, "list_assistant_bots", json!({})).await;
    let bots = listed["bots"].as_array().cloned().unwrap_or_default();
    assert!(
        bots.iter().all(|b| b["name"] != ""),
        "aucun bot vide ne doit être créé"
    );

    let (body, is_error) = call(
        &state,
        &user,
        &ws,
        "send_assistant_message",
        json!({ "content": "salut" }),
    )
    .await;
    assert!(is_error, "{body}");
}

#[tokio::test]
async fn bots_messages_routines_memories_are_user_scoped() {
    let (state, user_a, user_b, ws_a, ws_b) = setup().await;

    let (created, err) = call(
        &state,
        &user_a,
        &ws_a,
        "create_assistant_bot",
        json!({
            "name": "Nova",
            "instructions": "Réponds toujours en une phrase.",
            "shape": "heart",
            "color": "violet"
        }),
    )
    .await;
    assert!(!err, "{created}");
    let bot_id = created["bot"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["bot"]["instructions"], "Réponds toujours en une phrase.");
    assert_eq!(created["bot"]["intro_queued"], true);

    let (listed_a, _) = call(&state, &user_a, &ws_a, "list_assistant_bots", json!({})).await;
    let names_a: Vec<_> = listed_a["bots"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["name"].as_str())
        .collect();
    assert!(names_a.contains(&"Nova"), "{listed_a}");

    let (listed_b, _) = call(&state, &user_b, &ws_b, "list_assistant_bots", json!({})).await;
    let names_b: Vec<_> = listed_b["bots"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["name"].as_str())
        .collect();
    assert!(!names_b.contains(&"Nova"), "fuite inter-comptes : {listed_b}");

    let (stolen, stolen_err) = call(
        &state,
        &user_b,
        &ws_b,
        "update_assistant_bot",
        json!({ "bot_id": bot_id, "name": "Pirate", "user_uuid": user_a }),
    )
    .await;
    assert!(stolen_err, "{stolen}");

    let (updated, err) = call(
        &state,
        &user_a,
        &ws_a,
        "update_assistant_bot",
        json!({ "bot_id": bot_id, "name": "Nova 2", "instructions": "Sois bref." }),
    )
    .await;
    assert!(!err, "{updated}");
    assert_eq!(updated["bot"]["name"], "Nova 2");
    assert_eq!(updated["bot"]["instructions"], "Sois bref.");

    let (sent, err) = call(
        &state,
        &user_a,
        &ws_a,
        "send_assistant_message",
        json!({
            "bot_id": bot_id,
            "content": "Bonjour Nova",
            "wait_for_reply": true,
            "timeout_seconds": 20
        }),
    )
    .await;
    assert!(!err, "{sent}");
    assert!(sent["user_message_id"].as_str().unwrap().len() > 8, "{sent}");
    assert!(
        sent["reply"].as_str().unwrap_or("").len() > 0,
        "réponse attendue : {sent}"
    );

    let (queued, err) = call(
        &state,
        &user_a,
        &ws_a,
        "send_assistant_message",
        json!({
            "bot_id": bot_id,
            "content": "Message asynchrone",
            "wait_for_reply": false
        }),
    )
    .await;
    assert!(!err, "{queued}");
    assert_eq!(queued["queued"], true);

    let (messages, err) = call(
        &state,
        &user_a,
        &ws_a,
        "list_assistant_messages",
        json!({ "bot_id": bot_id, "limit": 20 }),
    )
    .await;
    assert!(!err, "{messages}");
    let contents: Vec<_> = messages["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["content"].as_str())
        .collect();
    assert!(contents.iter().any(|c| c.contains("Bonjour Nova")), "{messages}");

    let (foreign_msgs, foreign_err) = call(
        &state,
        &user_b,
        &ws_b,
        "list_assistant_messages",
        json!({ "bot_id": bot_id }),
    )
    .await;
    assert!(foreign_err, "{foreign_msgs}");

    let (routine, err) = call(
        &state,
        &user_a,
        &ws_a,
        "create_assistant_routine",
        json!({
            "bot_id": bot_id,
            "name": "Veille matin",
            "prompt": "Dis-moi s'il y a du nouveau.",
            "schedule": "0 8 * * *",
            "timezone": "Europe/Paris"
        }),
    )
    .await;
    assert!(!err, "{routine}");
    let routine_id = routine["routine"]["id"].as_str().unwrap().to_string();
    let dumped = routine.to_string();
    assert!(!dumped.contains("webhook_path"), "{dumped}");
    assert!(!dumped.to_lowercase().contains("dfhook"), "{dumped}");

    let (routines_b, _) = call(
        &state,
        &user_b,
        &ws_b,
        "list_assistant_routines",
        json!({}),
    )
    .await;
    let ids_b: Vec<_> = routines_b["routines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert!(!ids_b.contains(&routine_id.as_str()), "{routines_b}");

    let (updated_r, err) = call(
        &state,
        &user_a,
        &ws_a,
        "update_assistant_routine",
        json!({ "id": routine_id, "enabled": false, "name": "Veille soir" }),
    )
    .await;
    assert!(!err, "{updated_r}");
    assert_eq!(updated_r["routine"]["enabled"], false);
    assert_eq!(updated_r["routine"]["name"], "Veille soir");
    assert_eq!(updated_r["routine"]["bot_id"], bot_id);

    sqlx::query(
        r#"INSERT INTO agent_memories
           (uuid, user_uuid, scope, agent_uuid, tier, kind, content, content_norm, source, confidence, pinned, created_by, created_at, updated_at)
           VALUES ('mem-a', $1, 'agent', $2, 'profile', 'fact', 'Nova aime le thé', 'nova aime le thé', 'user', 1, FALSE, 'user', now(), now())"#,
    )
    .bind(&user_a)
    .bind(&bot_id)
    .execute(&state.pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO agent_memories
           (uuid, user_uuid, scope, tier, kind, content, content_norm, source, confidence, pinned, created_by, created_at, updated_at)
           VALUES ('mem-b', $1, 'user', 'profile', 'preference', 'Boit du café', 'boit du cafe', 'user', 1, FALSE, 'user', now(), now())"#,
    )
    .bind(&user_b)
    .execute(&state.pool)
    .await
    .unwrap();

    let (mem_a, err) = call(
        &state,
        &user_a,
        &ws_a,
        "list_assistant_memories",
        json!({ "bot_id": bot_id, "query": "thé" }),
    )
    .await;
    assert!(!err, "{mem_a}");
    let mem_text = mem_a.to_string();
    assert!(mem_text.contains("thé") || mem_text.contains("the"), "{mem_a}");
    assert!(!mem_text.contains("café"), "{mem_a}");

    let (mem_b, _) = call(
        &state,
        &user_b,
        &ws_b,
        "list_assistant_memories",
        json!({ "query": "thé" }),
    )
    .await;
    assert!(!mem_b.to_string().contains("Nova aime"), "{mem_b}");

    let (ran, _) = call(
        &state,
        &user_a,
        &ws_a,
        "run_assistant_routine_now",
        json!({ "id": routine_id }),
    )
    .await;
    assert!(ran.get("status").is_some(), "{ran}");

    let (deleted_r, err) = call(
        &state,
        &user_a,
        &ws_a,
        "delete_assistant_routine",
        json!({ "id": routine_id }),
    )
    .await;
    assert!(!err, "{deleted_r}");

    let (deleted, err) = call(
        &state,
        &user_a,
        &ws_a,
        "delete_assistant_bot",
        json!({ "bot_id": bot_id }),
    )
    .await;
    assert!(!err, "{deleted}");
}

#[tokio::test]
async fn settings_never_expose_provider_secrets() {
    let (state, user, _, ws, _) = setup().await;
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query(
        r#"INSERT INTO llm_providers
           (id, catalog_id, name, provider, api_key, base_url, model, is_default, enabled, priority, healthy, user_uuid, created_at, updated_at)
           VALUES ('p1', 'openai', 'OpenAI', 'openai', 'sk-live-SECRET-KEY-VALUE', 'https://api.openai.com/v1', 'gpt-4o-mini', 1, 1, 1, 1, $1, $2, $2)"#,
    )
    .bind(&user)
    .bind(&now)
    .execute(&state.pool)
    .await
    .unwrap();

    let (settings, err) = call(&state, &user, &ws, "get_assistant_settings", json!({})).await;
    assert!(!err, "{settings}");
    let dumped = settings.to_string();
    assert!(!dumped.contains("sk-live-SECRET-KEY-VALUE"), "{dumped}");
    assert!(settings["providers"][0].get("api_key").is_none(), "{dumped}");
    assert_eq!(settings["language"], "fr");
    assert_eq!(settings["timezone"], "Europe/Paris");
    assert_eq!(settings["providers"][0]["has_api_key"], true);
    assert_eq!(settings["providers"][0]["available"], true);
}

#[tokio::test]
async fn read_only_token_cannot_call_assistant_tools() {
    let (state, user, _, ws, _) = setup().await;
    let resp = crate::mcp_routes::mcp_handle_one(
        &state,
        &user,
        &["read".into()],
        &ws,
        "http://localhost",
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "list_assistant_bots", "arguments": {} },
        }),
    )
    .await
    .unwrap();
    assert_eq!(resp["error"]["code"], -32001);
}
