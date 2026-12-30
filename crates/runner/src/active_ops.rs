//! Registre en processus des opérations runner encore en cours.
//!
//! `updated_at` est réécrit par la sync périodique : il ne peut pas servir à
//! juger qu'une opération est périmée. Ce registre ne survit pas à un
//! redémarrage de DevForge — après reboot, plus rien n'est « en cours ».

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Au-delà, une opération encore enregistrée est considérée comme bloquée.
pub const OP_IN_PROGRESS_STALE: Duration = Duration::from_secs(10 * 60);

#[derive(Clone)]
struct ActiveOp {
    container_name: String,
    kind: String,
    started: Instant,
}

fn registry() -> &'static Mutex<HashMap<String, ActiveOp>> {
    static ACTIVE: OnceLock<Mutex<HashMap<String, ActiveOp>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn is_in_progress_status(op_status: &str) -> bool {
    matches!(
        op_status.trim().to_ascii_lowercase().as_str(),
        "creating"
            | "pulling"
            | "starting"
            | "recreating"
            | "stopping"
            | "starting_action"
            | "restarting"
            | "deleting"
    )
}

fn is_fresh(op: &ActiveOp) -> bool {
    op.started.elapsed() < OP_IN_PROGRESS_STALE
}

/// Enregistre ou termine une opération. `idle` / `failed` retirent l'entrée.
pub fn note_runner_op(id: &str, container_name: &str, op_status: &str) {
    let Ok(mut map) = registry().lock() else {
        return;
    };
    if is_in_progress_status(op_status) {
        map.insert(
            id.to_string(),
            ActiveOp {
                container_name: container_name.to_string(),
                kind: op_status.trim().to_ascii_lowercase(),
                started: Instant::now(),
            },
        );
    } else {
        map.remove(id);
    }
}

/// Opération encore réellement en cours pour ce runner.
pub fn runner_op_in_progress(id: &str) -> bool {
    let Ok(map) = registry().lock() else {
        return false;
    };
    map.get(id).is_some_and(is_fresh)
}

/// Recréation encore active : la politique de relance ignore ce conteneur.
pub fn runner_container_recreate_blocks_reconcile(container_name: &str) -> bool {
    let Ok(map) = registry().lock() else {
        return false;
    };
    map.values().any(|op| {
        op.container_name == container_name
            && matches!(op.kind.as_str(), "recreating" | "pulling" | "starting")
            && is_fresh(op)
    })
}

#[cfg(test)]
pub fn note_runner_op_started_ago(
    id: &str,
    container_name: &str,
    op_status: &str,
    ago: Duration,
) {
    note_runner_op(id, container_name, op_status);
    if let Ok(mut map) = registry().lock() {
        if let Some(op) = map.get_mut(id) {
            op.started = Instant::now() - ago;
        }
    }
}

#[cfg(test)]
pub fn clear_runner_op(id: &str) {
    if let Ok(mut map) = registry().lock() {
        map.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_tracks_fresh_ops_and_ignores_stale_or_finished() {
        let id = "rn_registry_test";
        clear_runner_op(id);
        assert!(!runner_op_in_progress(id));
        note_runner_op(id, "github-runner-ci", "stopping");
        assert!(runner_op_in_progress(id));
        note_runner_op_started_ago(id, "github-runner-ci", "stopping", Duration::from_secs(11 * 60));
        assert!(!runner_op_in_progress(id));
        note_runner_op(id, "github-runner-ci", "recreating");
        assert!(runner_container_recreate_blocks_reconcile("github-runner-ci"));
        note_runner_op(id, "github-runner-ci", "failed");
        assert!(!runner_op_in_progress(id));
        assert!(!runner_container_recreate_blocks_reconcile("github-runner-ci"));
        clear_runner_op(id);
    }
}
