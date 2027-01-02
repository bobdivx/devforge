//! Accès des bots assistant à la machine réelle, via l'agent hôte local
//! ou, pour un autre nœud, via `POST /internal/host`.

use devforge_cluster::NodeStatus;
use devforge_host::{call, discover, HostOp, HostReply};
use serde_json::{json, Value};

use crate::state::AppState;

pub fn is_host_tool(name: &str) -> bool {
    devforge_assistant::is_host_tool(name)
}

pub async fn dispatch(state: &AppState, tool: &str, args: &Value) -> Result<Value, String> {
    let node_ref = arg(args, "node");
    let (target_id, target_name, local) = resolve_node(state, &node_ref).await?;
    let op = op_from_tool(tool, args)?;
    let reply = if local {
        let endpoint = discover()?;
        call(&endpoint, &op).await?
    } else {
        remote_host(state, &target_id, &op).await?
    };
    Ok(reply_json(reply, &target_id, &target_name))
}

pub async fn grant(state: &AppState, node_ref: &str, path: &str, all: bool) -> Result<Value, String> {
    let (target_id, target_name, local) = resolve_node(state, node_ref).await?;
    let op = HostOp::Grant {
        path: path.trim().to_string(),
        all,
    };
    let reply = if local {
        let endpoint = discover()?;
        call(&endpoint, &op).await?
    } else {
        remote_host(state, &target_id, &op).await?
    };
    Ok(reply_json(reply, &target_id, &target_name))
}

pub async fn run_local(op: &HostOp) -> Result<HostReply, String> {
    let endpoint = discover()?;
    call(&endpoint, op).await
}

fn op_from_tool(tool: &str, args: &Value) -> Result<HostOp, String> {
    Ok(match tool {
        "node_exec" => {
            let command = arg(args, "command");
            if command.is_empty() {
                return Err("Indique la commande à exécuter.".into());
            }
            let timeout = args
                .get("timeout_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(30)
                .clamp(1, 120);
            HostOp::Exec {
                command,
                workdir: arg(args, "workdir"),
                timeout_secs: timeout,
            }
        }
        "node_list_files" => HostOp::List {
            path: required(args, "path")?,
        },
        "node_read_file" => HostOp::Read {
            path: required(args, "path")?,
        },
        "node_write_file" => HostOp::Write {
            path: required(args, "path")?,
            content: args
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        },
        "node_mkdir" => HostOp::Mkdir {
            path: required(args, "path")?,
        },
        "node_move" => HostOp::Move {
            from: required(args, "from")?,
            to: required(args, "to")?,
        },
        "node_delete" => HostOp::Delete {
            path: required(args, "path")?,
            recursive: args
                .get("recursive")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        },
        _ => return Err(format!("Outil hôte inconnu : {tool}.")),
    })
}

async fn resolve_node(
    state: &AppState,
    node_ref: &str,
) -> Result<(String, String, bool), String> {
    let local = state.cluster.local().await.ok();
    let local_id = local
        .as_ref()
        .map(|l| l.node_id.clone())
        .unwrap_or_default();
    let wants_local = node_ref.is_empty()
        || node_ref.eq_ignore_ascii_case("default")
        || node_ref.eq_ignore_ascii_case("local")
        || (!local_id.is_empty() && node_ref == local_id);
    if wants_local {
        let name = if local_id.is_empty() || local_id == "default" {
            "local".to_string()
        } else {
            local_id.clone()
        };
        return Ok(("default".into(), name, true));
    }
    let nodes = state.cluster.list_nodes().await.map_err(|e| e.to_string())?;
    let found = nodes.iter().find(|n| n.id == node_ref).or_else(|| {
        nodes
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(node_ref))
    });
    let Some(node) = found else {
        return Err(format!("Machine introuvable : {node_ref}."));
    };
    if node.status == NodeStatus::Offline {
        return Err(format!("La machine « {} » est hors ligne.", node.name));
    }
    if node.drained {
        return Err(format!(
            "La machine « {} » est en maintenance (drain).",
            node.name
        ));
    }
    let is_local = node.id == local_id
        || ((local_id.is_empty() || local_id == "default") && node.id == "default");
    Ok((node.id.clone(), node.name.clone(), is_local))
}

async fn remote_host(state: &AppState, node_id: &str, op: &HostOp) -> Result<HostReply, String> {
    let node = state
        .cluster
        .list_nodes()
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|n| n.id == node_id)
        .ok_or_else(|| format!("Machine introuvable : {node_id}."))?;
    let url = node.advertise_url.trim().trim_end_matches('/');
    if url.is_empty() {
        return Err(format!("La machine « {} » n'a pas d'URL.", node.name));
    }
    let secret = state
        .cluster
        .store()
        .get_node_secret(node_id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Secret de nœud manquant.".to_string())?;
    let endpoint = format!("{url}/internal/host");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(130))
        .build()
        .map_err(|e| e.to_string())?;
    let res = client
        .post(&endpoint)
        .bearer_auth(secret)
        .json(op)
        .send()
        .await
        .map_err(|e| format!("Machine « {} » injoignable : {e}", node.name))?;
    if !res.status().is_success() {
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        return Err(format!("Machine « {} » HTTP {status}: {text}", node.name));
    }
    res.json::<HostReply>()
        .await
        .map_err(|e| format!("Réponse hôte invalide : {e}"))
}

fn reply_json(reply: HostReply, node_id: &str, node_name: &str) -> Value {
    let mut value = serde_json::to_value(&reply).unwrap_or_else(|_| json!({"ok": false}));
    if let Some(obj) = value.as_object_mut() {
        obj.insert("node_id".into(), json!(node_id));
        obj.insert("node_name".into(), json!(node_name));
        if reply.ok {
            if let Some(exit_ok) = reply.data.get("ok_exit").and_then(|v| v.as_bool()) {
                obj.insert("ok".into(), json!(exit_ok));
            }
        }
    }
    value
}

fn arg(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

fn required(args: &Value, key: &str) -> Result<String, String> {
    let value = arg(args, key);
    if value.is_empty() {
        Err(format!("Indique {key}."))
    } else {
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn builds_exec_and_file_ops() {
        let exec = op_from_tool(
            "node_exec",
            &json!({"command": "uname -a", "workdir": "/DATA", "timeout_secs": 9}),
        )
        .unwrap();
        match exec {
            HostOp::Exec {
                command,
                workdir,
                timeout_secs,
            } => {
                assert_eq!(command, "uname -a");
                assert_eq!(workdir, "/DATA");
                assert_eq!(timeout_secs, 9);
            }
            other => panic!("{other:?}"),
        }
        let write = op_from_tool(
            "node_write_file",
            &json!({"path": "/DATA/note.txt", "content": "ok"}),
        )
        .unwrap();
        match write {
            HostOp::Write { path, content } => {
                assert_eq!(path, "/DATA/note.txt");
                assert_eq!(content, "ok");
            }
            other => panic!("{other:?}"),
        }
        assert!(op_from_tool("node_exec", &json!({})).is_err());
    }
}
