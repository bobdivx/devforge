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

/// Retire l'entrée du registre, quel que soit le statut persisté.
pub fn release_runner_op(id: &str) {
    if let Ok(mut map) = registry().lock() {
        map.remove(id);
    }
}

/// Libère l'opération à la sortie de portée, y compris sur `?` ou panique.
/// `disarm` laisse l'entrée en place quand le travail continue dans une tâche
/// spawnée (création / recréation distante encore en vol).
pub struct RunnerOpGuard {
    id: String,
    active: bool,
}

impl RunnerOpGuard {
    pub fn begin(id: &str, container_name: &str, op_status: &str) -> Self {
        note_runner_op(id, container_name, op_status);
        Self {
            id: id.to_string(),
            active: true,
        }
    }

    /// Reprend une opération déjà enregistrée sans remettre le chrono à zéro.
    pub fn adopt(id: &str) -> Self {
        Self {
            id: id.to_string(),
            active: true,
        }
    }

    pub fn disarm(mut self) {
        self.active = false;
    }
}

impl Drop for RunnerOpGuard {
    fn drop(&mut self) {
        if self.active {
            release_runner_op(&self.id);
        }
    }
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
    release_runner_op(id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_tracks_fresh_ops_and_ignores_stale_or_finished() {
        let id = "rn_registry_test_unique";
        clear_runner_op(id);
        assert!(!runner_op_in_progress(id));
        note_runner_op(id, "github-runner-registry-unique", "stopping");
        assert!(runner_op_in_progress(id));
        note_runner_op_started_ago(
            id,
            "github-runner-registry-unique",
            "stopping",
            Duration::from_secs(11 * 60),
        );
        assert!(!runner_op_in_progress(id));
        note_runner_op(id, "github-runner-registry-unique", "recreating");
        assert!(runner_container_recreate_blocks_reconcile(
            "github-runner-registry-unique"
        ));
        note_runner_op(id, "github-runner-registry-unique", "failed");
        assert!(!runner_op_in_progress(id));
        assert!(!runner_container_recreate_blocks_reconcile(
            "github-runner-registry-unique"
        ));
        clear_runner_op(id);
    }

    #[test]
    fn drop_guard_releases_unless_disarmed() {
        let id = "rn_guard_drop";
        clear_runner_op(id);
        {
            let _guard = RunnerOpGuard::begin(id, "github-runner-guard", "stopping");
            assert!(runner_op_in_progress(id));
        }
        assert!(!runner_op_in_progress(id));

        let guard = RunnerOpGuard::begin(id, "github-runner-guard", "recreating");
        guard.disarm();
        assert!(runner_op_in_progress(id));
        {
            let _guard = RunnerOpGuard::adopt(id);
            assert!(runner_op_in_progress(id));
        }
        assert!(!runner_op_in_progress(id));
        clear_runner_op(id);
    }
}
