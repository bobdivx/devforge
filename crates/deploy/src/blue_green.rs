//! Bascule blue-green : un seul conteneur au nom canonique sert le hostname.
//!
//! Le candidat tourne sous `{name}-new` jusqu’à la bascule. L’ancien conteneur
//! n’est retiré du nom de production qu’après arrêt ; s’il ne peut pas être
//! supprimé, il est renommé `{name}-retired`, privé de restart, et ne doit
//! plus revenir dans le trafic.

use crate::docker;
use crate::{ExecResult, LogBuffer, RemoteExecutor};

const ATTEMPTS: u32 = 3;

pub fn candidate_name(name: &str) -> String {
    format!("{name}-new")
}

pub fn retired_name(name: &str) -> String {
    format!("{name}-retired")
}

fn sh(name: &str) -> String {
    docker::shell_escape(name)
}

fn exists_cmd(name: &str) -> String {
    format!(
        "docker ps -a --filter {} --format '{{{{.ID}}}}'",
        sh(&format!("name=^{name}$"))
    )
}

fn running_cmd(name: &str) -> String {
    format!(
        "docker inspect {} --format '{{{{.State.Running}}}}'",
        sh(name)
    )
}

fn routed_cmd(name: &str) -> String {
    format!(
        "docker inspect {} --format '{{{{index .Config.Labels \"traefik.enable\"}}}}'",
        sh(name)
    )
}

/// Présence d’un conteneur. `Unknown` = inspect impossible : aucune action destructive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Present,
    Absent,
    Unknown,
}

/// État d’exécution. `Unknown` n’autorise ni suppression ni démarrage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    Running,
    Stopped,
    Absent,
    Unknown,
}

fn inspect_says_missing(output: &str) -> bool {
    let l = output.to_ascii_lowercase();
    l.contains("no such object") || l.contains("no such container")
}

fn brief(output: &str) -> String {
    let t = output.trim();
    if t.chars().count() <= 400 {
        t.to_string()
    } else {
        t.chars().take(400).collect::<String>() + "…"
    }
}

async fn exec(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    command: &str,
    timeout_secs: u64,
) -> Result<ExecResult, String> {
    executor
        .exec(server, workdir, command, timeout_secs)
        .await
        .map_err(|e| e.to_string())
}

fn looks_like_container_id(output: &str) -> bool {
    output.lines().any(|line| {
        let id = line.trim();
        (12..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_hexdigit())
    })
}

pub async fn container_presence(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
) -> Presence {
    match exec(executor, server, workdir, &exists_cmd(name), 10).await {
        Ok(r) if r.ok && looks_like_container_id(&r.output) => Presence::Present,
        Ok(r) if r.ok && r.output.trim().is_empty() => Presence::Absent,
        Ok(_) | Err(_) => Presence::Unknown,
    }
}

pub async fn container_liveness(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
) -> Liveness {
    match exec(executor, server, workdir, &running_cmd(name), 10).await {
        Ok(r) if r.ok && r.output.trim().eq_ignore_ascii_case("true") => Liveness::Running,
        Ok(r) if r.ok && r.output.trim().eq_ignore_ascii_case("false") => Liveness::Stopped,
        Ok(r) if inspect_says_missing(&r.output) => Liveness::Absent,
        Ok(_) | Err(_) => Liveness::Unknown,
    }
}

fn health_cmd(name: &str) -> String {
    format!(
        "docker inspect {} --format '{{{{.State.Status}}}}|{{{{if .State.Health}}}}{{{{.State.Health.Status}}}}{{{{end}}}}'",
        sh(name)
    )
}

/// `Some(true)` prêt, `Some(false)` confirmé pas prêt, `None` état inconnu.
pub async fn container_ready(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
) -> Option<bool> {
    match exec(executor, server, workdir, &health_cmd(name), 10).await {
        Ok(r) if r.ok => {
            let line = r.output.trim();
            let (status, health) = line.split_once('|').unwrap_or((line, ""));
            if status != "running" {
                return Some(false);
            }
            if health.is_empty() || health == "healthy" {
                Some(true)
            } else {
                Some(false)
            }
        }
        Ok(r) if inspect_says_missing(&r.output) => Some(false),
        Ok(_) | Err(_) => None,
    }
}

/// `Some(true)` si `traefik.enable=true`, `Some(false)` si inspecté sans ce label,
/// `None` si l’état est inconnu.
pub async fn container_routed(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
) -> Option<bool> {
    match exec(executor, server, workdir, &routed_cmd(name), 10).await {
        Ok(r) if r.ok => {
            let v = r.output.trim();
            Some(v.eq_ignore_ascii_case("true"))
        }
        Ok(r) if inspect_says_missing(&r.output) => Some(false),
        Ok(_) | Err(_) => None,
    }
}

async fn exec_retry(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    command: &str,
    timeout_secs: u64,
    logs: &mut LogBuffer,
    label: &str,
) -> bool {
    for attempt in 1..=ATTEMPTS {
        match exec(executor, server, workdir, command, timeout_secs).await {
            Ok(r) if r.ok => {
                if attempt > 1 {
                    logs.push_str(&format!(
                        "[blue-green] {label} réussi à la tentative {attempt}\n"
                    ));
                }
                return true;
            }
            Ok(r) => {
                logs.push_str(&format!(
                    "[blue-green] {label} échec tentative {attempt}/{ATTEMPTS} exit={} {}\n",
                    r.exit_code,
                    brief(&r.output)
                ));
            }
            Err(e) => {
                logs.push_str(&format!(
                    "[blue-green] {label} erreur tentative {attempt}/{ATTEMPTS}: {e}\n"
                ));
            }
        }
        if attempt < ATTEMPTS {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
    }
    false
}

async fn disable_restart(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    logs: &mut LogBuffer,
) {
    let cmd = format!("docker update --restart=no {}", sh(name));
    match exec(executor, server, workdir, &cmd, 15).await {
        Ok(r) if r.ok => {}
        Ok(r) => logs.push_str(&format!(
            "[blue-green] restart=no {name} exit={} {}\n",
            r.exit_code,
            brief(&r.output)
        )),
        Err(e) => logs.push_str(&format!("[blue-green] restart=no {name} erreur: {e}\n")),
    }
}

async fn stop_container(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    logs: &mut LogBuffer,
) -> bool {
    match container_liveness(executor, server, workdir, name).await {
        Liveness::Absent => return true,
        Liveness::Unknown => {
            logs.push_str(&format!(
                "[blue-green] État de {name} inconnu — arrêt non tenté\n"
            ));
            return false;
        }
        Liveness::Stopped => {
            disable_restart(executor, server, workdir, name, logs).await;
            return true;
        }
        Liveness::Running => {}
    }
    let cmd = format!("docker stop {}", sh(name));
    let stopped = exec_retry(
        executor,
        server,
        workdir,
        &cmd,
        30,
        logs,
        &format!("arrêt {name}"),
    )
    .await;
    disable_restart(executor, server, workdir, name, logs).await;
    stopped || container_liveness(executor, server, workdir, name).await == Liveness::Stopped
}

async fn remove_container(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    logs: &mut LogBuffer,
) -> bool {
    match container_presence(executor, server, workdir, name).await {
        Presence::Absent => return true,
        Presence::Unknown => {
            logs.push_str(&format!(
                "[blue-green] Présence de {name} inconnue — suppression non tentée\n"
            ));
            return false;
        }
        Presence::Present => {}
    }
    let cmd = format!("docker rm -f {}", sh(name));
    let _ = exec_retry(
        executor,
        server,
        workdir,
        &cmd,
        30,
        logs,
        &format!("suppression {name}"),
    )
    .await;
    container_presence(executor, server, workdir, name).await == Presence::Absent
}

/// Libère le nom `name` : suppression, sinon renommage `{name}-retired` arrêté
/// et sans politique de restart. Retourne true si `name` n’existe plus.
pub async fn release_canonical_name(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    logs: &mut LogBuffer,
) -> bool {
    match container_presence(executor, server, workdir, name).await {
        Presence::Absent => return true,
        Presence::Unknown => {
            logs.push_str(&format!(
                "[blue-green] Présence de {name} inconnue — nom canonique non considéré libre\n"
            ));
            return false;
        }
        Presence::Present => {}
    }
    logs.push_str(&format!(
        "[blue-green] Retrait de l’ancien conteneur {name} ...\n"
    ));
    let _ = stop_container(executor, server, workdir, name, logs).await;
    if remove_container(executor, server, workdir, name, logs).await {
        logs.push_str(&format!("[blue-green] Ancien conteneur {name} supprimé\n"));
        return true;
    }

    logs.push_str(&format!(
        "[blue-green] Suppression de {name} impossible — retrait du trafic et du nom canonique\n"
    ));
    let retired = retired_name(name);
    match container_presence(executor, server, workdir, &retired).await {
        Presence::Unknown => {
            logs.push_str(&format!(
                "[blue-green] Présence de {retired} inconnue — retrait de {name} interrompu\n"
            ));
            return false;
        }
        Presence::Present => {
            let _ = stop_container(executor, server, workdir, &retired, logs).await;
            let _ = remove_container(executor, server, workdir, &retired, logs).await;
        }
        Presence::Absent => {}
    }
    if container_presence(executor, server, workdir, &retired).await != Presence::Absent {
        logs.push_str(&format!(
            "[blue-green] ❌ Impossible de libérer {retired} pour retirer {name}\n"
        ));
        let _ = stop_container(executor, server, workdir, name, logs).await;
        return false;
    }

    let rename = format!("docker rename {} {}", sh(name), sh(&retired));
    let renamed = exec_retry(
        executor,
        server,
        workdir,
        &rename,
        15,
        logs,
        &format!("renommage {name} → {retired}"),
    )
    .await;
    if renamed && container_presence(executor, server, workdir, name).await == Presence::Absent {
        let _ = stop_container(executor, server, workdir, &retired, logs).await;
        logs.push_str(&format!(
            "[blue-green] Ancien conteneur retiré sous {retired} (hors trafic, restart désactivé)\n"
        ));
        return true;
    }

    let _ = stop_container(executor, server, workdir, name, logs).await;
    logs.push_str(&format!(
        "[blue-green] ❌ {name} occupe encore le nom de production\n"
    ));
    false
}

async fn promote_candidate(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    logs: &mut LogBuffer,
) -> bool {
    let cand = candidate_name(name);
    match container_presence(executor, server, workdir, &cand).await {
        Presence::Absent => {
            return container_liveness(executor, server, workdir, name).await == Liveness::Running;
        }
        Presence::Unknown => return false,
        Presence::Present => {}
    }
    logs.push_str(&format!(
        "[blue-green] Renommage {cand} → {name} (production)\n"
    ));
    let rename = format!("docker rename {} {}", sh(&cand), sh(name));
    let _ = exec_retry(
        executor,
        server,
        workdir,
        &rename,
        15,
        logs,
        &format!("renommage {cand} → {name}"),
    )
    .await;
    container_presence(executor, server, workdir, name).await == Presence::Present
        && container_presence(executor, server, workdir, &cand).await == Presence::Absent
}

/// Vrai si le nom canonique tourne, le candidat a disparu, aucun `-retired`
/// n’est actif, et — si demandé — le canonique porte `traefik.enable=true`.
pub async fn verify_single_canonical(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    require_routing: bool,
    logs: &mut LogBuffer,
) -> bool {
    let cand = candidate_name(name);
    let retired = retired_name(name);
    let canonical = container_liveness(executor, server, workdir, name).await;
    let cand_presence = container_presence(executor, server, workdir, &cand).await;
    let retired_live = container_liveness(executor, server, workdir, &retired).await;
    let routed = if require_routing {
        container_routed(executor, server, workdir, name).await
    } else {
        Some(true)
    };
    let retired_running = retired_live == Liveness::Running;
    let retired_unknown = retired_live == Liveness::Unknown
        && container_presence(executor, server, workdir, &retired).await != Presence::Absent;
    if canonical == Liveness::Running
        && cand_presence == Presence::Absent
        && !retired_running
        && !retired_unknown
        && routed == Some(true)
    {
        logs.push_str(&format!(
            "[blue-green] ✅ Un seul conteneur canonique en service : {name}\n"
        ));
        true
    } else {
        logs.push_str(&format!(
            "[blue-green] ❌ État post-bascule invalide : canonique={canonical:?} candidat={cand_presence:?} retired={retired_live:?} routed={routed:?}\n"
        ));
        false
    }
}

/// Arrête l’ancien, libère le nom, promeut le candidat, vérifie l’état final.
pub async fn cutover(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    old_exists: bool,
    require_routing: bool,
    logs: &mut LogBuffer,
) -> bool {
    if old_exists {
        if !release_canonical_name(executor, server, workdir, name, logs).await {
            logs.push_str(
                "[blue-green] ❌ Bascule incomplète : l’ancien conteneur n’a pas pu être retiré\n",
            );
            logs.push_str(&format!(
                "[blue-green] Le candidat {} reste en service sous son nom temporaire\n",
                candidate_name(name)
            ));
            return false;
        }
    }
    if !promote_candidate(executor, server, workdir, name, logs).await {
        logs.push_str(&format!(
            "[blue-green] ❌ Renommage vers {name} échoué — le nouveau conteneur reste actif sous {}\n",
            candidate_name(name)
        ));
        return false;
    }
    if verify_single_canonical(executor, server, workdir, name, require_routing, logs).await {
        logs.push_str("[blue-green] ✅ Basculement terminé (zero-downtime deploy)\n");
        true
    } else {
        false
    }
}

async fn cleanup_retired(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    logs: &mut LogBuffer,
) {
    let retired = retired_name(name);
    match container_presence(executor, server, workdir, &retired).await {
        Presence::Absent | Presence::Unknown => return,
        Presence::Present => {}
    }
    match container_liveness(executor, server, workdir, &retired).await {
        Liveness::Running => {
            logs.push_str(&format!(
                "[blue-green] Conteneur retiré {retired} encore actif — arrêt\n"
            ));
            let _ = stop_container(executor, server, workdir, &retired, logs).await;
        }
        Liveness::Stopped => {
            disable_restart(executor, server, workdir, &retired, logs).await;
        }
        Liveness::Absent | Liveness::Unknown => return,
    }
    if remove_container(executor, server, workdir, &retired, logs).await {
        logs.push_str(&format!("[blue-green] Résidu {retired} supprimé\n"));
    }
}

/// Récupère un `{name}-new` laissé par une bascule précédente sans tuer
/// la version qui sert encore le trafic.
pub async fn recover_leftover(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    require_routing: bool,
    logs: &mut LogBuffer,
) -> bool {
    cleanup_retired(executor, server, workdir, name, logs).await;

    let cand = candidate_name(name);
    match container_presence(executor, server, workdir, &cand).await {
        Presence::Absent => return true,
        Presence::Unknown => {
            logs.push_str(&format!(
                "[blue-green] Présence de {cand} inconnue — récupération annulée, aucun conteneur touché\n"
            ));
            return false;
        }
        Presence::Present => {}
    }

    let cand_live = container_liveness(executor, server, workdir, &cand).await;
    let prod_live = container_liveness(executor, server, workdir, name).await;
    if cand_live == Liveness::Unknown || prod_live == Liveness::Unknown {
        logs.push_str(
            "[blue-green] État des conteneurs inconnu — récupération annulée, aucun conteneur touché\n",
        );
        return false;
    }

    if cand_live != Liveness::Running {
        logs.push_str(&format!(
            "[blue-green] Candidat résiduel {cand} arrêté — suppression, il ne sert pas le trafic\n"
        ));
        return remove_container(executor, server, workdir, &cand, logs).await;
    }

    // Production confirmée en cours : ne jamais l’arrêter pour promouvoir `-new`.
    // Un candidat n’est routé qu’après healthcheck ; un redémarrage pendant cette
    // fenêtre laisserait un `-new` joignable mais sans labels.
    if prod_live == Liveness::Running {
        logs.push_str(&format!(
            "[blue-green] {name} sert encore — suppression du candidat {cand}, production conservée\n"
        ));
        return remove_container(executor, server, workdir, &cand, logs).await;
    }

    // Le canonique est absent ou arrêté. Traefik : ne promouvoir que si `-new`
    // est déjà routé. Sans Traefik : ne promouvoir que s’il est prêt.
    if require_routing {
        match container_routed(executor, server, workdir, &cand).await {
            Some(true) => {}
            Some(false) => {
                logs.push_str(&format!(
                    "[blue-green] {cand} n’a pas les labels de routage — suppression, promotion refusée\n"
                ));
                return remove_container(executor, server, workdir, &cand, logs).await;
            }
            None => {
                logs.push_str(&format!(
                    "[blue-green] Labels de {cand} inconnus — promotion refusée, aucun conteneur touché\n"
                ));
                return false;
            }
        }
    } else {
        match container_ready(executor, server, workdir, &cand).await {
            Some(true) => {}
            Some(false) => {
                logs.push_str(&format!(
                    "[blue-green] {cand} n’est pas prêt — suppression, promotion refusée\n"
                ));
                return remove_container(executor, server, workdir, &cand, logs).await;
            }
            None => {
                logs.push_str(&format!(
                    "[blue-green] Santé de {cand} inconnue — promotion refusée, aucun conteneur touché\n"
                ));
                return false;
            }
        }
    }

    logs.push_str(&format!(
        "[blue-green] {cand} est la version en service — promotion vers {name}\n"
    ));

    if prod_live == Liveness::Stopped
        && !release_canonical_name(executor, server, workdir, name, logs).await
    {
        logs.push_str(&format!(
            "[blue-green] ❌ Impossible de récupérer {cand} : {name} toujours présent. Le candidat n’est pas supprimé.\n"
        ));
        return false;
    }
    if !promote_candidate(executor, server, workdir, name, logs).await {
        logs.push_str(&format!(
            "[blue-green] ❌ Promotion de {cand} échouée — conservation du candidat en service\n"
        ));
        return false;
    }
    verify_single_canonical(executor, server, workdir, name, require_routing, logs).await
}

/// Annulation d’une bascule en cours : ne supprime `-new` que si le nom
/// canonique sert encore. Sinon `-new` est la version vivante.
pub async fn abort_candidate(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    require_routing: bool,
    logs: &mut LogBuffer,
) {
    let cand = candidate_name(name);
    match container_presence(executor, server, workdir, &cand).await {
        Presence::Absent => return,
        Presence::Unknown => {
            logs.push_str(&format!(
                "[blue-green] Annulation : présence de {cand} inconnue — aucune suppression\n"
            ));
            return;
        }
        Presence::Present => {}
    }
    let prod_live = container_liveness(executor, server, workdir, name).await;
    if prod_live == Liveness::Unknown {
        logs.push_str(&format!(
            "[blue-green] Annulation : état de {name} inconnu — {cand} conservé\n"
        ));
        return;
    }
    if prod_live == Liveness::Running {
        logs.push_str(&format!(
            "[blue-green] Annulation : suppression du candidat {cand}\n"
        ));
        let _ = remove_container(executor, server, workdir, &cand, logs).await;
        return;
    }
    // Production arrêtée ou absente. Traefik : ne conserver `-new` que s’il
    // est routé. Sans Traefik : le conserver s’il tourne, car il peut être
    // le seul processus qui sert le port hôte.
    if !require_routing {
        match container_liveness(executor, server, workdir, &cand).await {
            Liveness::Running => {
                logs.push_str(&format!(
                    "[blue-green] Annulation : {cand} conservé, seul conteneur en service hors Traefik\n"
                ));
            }
            Liveness::Stopped | Liveness::Absent => {
                logs.push_str(&format!(
                    "[blue-green] Annulation : {cand} arrêté — suppression\n"
                ));
                let _ = remove_container(executor, server, workdir, &cand, logs).await;
            }
            Liveness::Unknown => {
                logs.push_str(&format!(
                    "[blue-green] Annulation : état de {cand} inconnu — conservation\n"
                ));
            }
        }
        return;
    }
    match container_routed(executor, server, workdir, &cand).await {
        Some(true) if prod_live == Liveness::Absent => {
            logs.push_str(&format!(
                "[blue-green] Annulation : {cand} conservé, seul conteneur routé\n"
            ));
        }
        Some(true) => {
            logs.push_str(&format!(
                "[blue-green] Annulation : {cand} routé conservé, {name} est arrêté\n"
            ));
        }
        Some(false) => {
            logs.push_str(&format!(
                "[blue-green] Annulation : {cand} sans labels de routage — suppression\n"
            ));
            let _ = remove_container(executor, server, workdir, &cand, logs).await;
        }
        None => {
            logs.push_str(&format!(
                "[blue-green] Annulation : labels de {cand} inconnus — conservation\n"
            ));
        }
    }
}

/// Retire un candidat dont le healthcheck a échoué, sans toucher à la prod.
pub async fn discard_failed_candidate(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    require_routing: bool,
    logs: &mut LogBuffer,
) {
    let cand = candidate_name(name);
    match container_presence(executor, server, workdir, &cand).await {
        Presence::Absent => return,
        Presence::Unknown => {
            logs.push_str(&format!(
                "[blue-green] ⚠️ Présence de {cand} inconnue — candidat conservé\n"
            ));
            return;
        }
        Presence::Present => {}
    }
    let prod_live = container_liveness(executor, server, workdir, name).await;
    if prod_live == Liveness::Unknown {
        logs.push_str(&format!(
            "[blue-green] ⚠️ État de {name} inconnu — candidat {cand} conservé\n"
        ));
        return;
    }

    let keep = if !require_routing {
        false
    } else {
        match container_routed(executor, server, workdir, &cand).await {
            None => {
                logs.push_str(&format!(
                    "[blue-green] ⚠️ Labels de {cand} inconnus — candidat conservé\n"
                ));
                return;
            }
            Some(true) if prod_live == Liveness::Absent => true,
            Some(_) => false,
        }
    };
    if keep {
        logs.push_str(&format!(
            "[blue-green] ⚠️ Candidat {cand} conservé : seul conteneur routé, production absente\n"
        ));
        return;
    }
    if !remove_container(executor, server, workdir, &cand, logs).await {
        logs.push_str(&format!(
            "[blue-green] ⚠️ Candidat {cand} toujours présent après échec healthcheck\n"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ExecResult;
    use async_trait::async_trait;
    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct Ctr {
        running: bool,
        ready: bool,
        routed: bool,
    }

    struct FakeDocker {
        containers: Mutex<HashMap<String, Ctr>>,
        fail_rm: Mutex<HashSet<String>>,
        fail_rename_from: Mutex<HashSet<String>>,
        fail_inspect: Mutex<HashSet<String>>,
    }

    impl FakeDocker {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                containers: Mutex::new(HashMap::new()),
                fail_rm: Mutex::new(HashSet::new()),
                fail_rename_from: Mutex::new(HashSet::new()),
                fail_inspect: Mutex::new(HashSet::new()),
            })
        }

        fn insert(&self, name: &str, running: bool, ready: bool) {
            self.insert_routed(name, running, ready, true);
        }

        fn insert_routed(&self, name: &str, running: bool, ready: bool, routed: bool) {
            self.containers.lock().unwrap().insert(
                name.to_string(),
                Ctr {
                    running,
                    ready,
                    routed,
                },
            );
        }

        fn fail_inspect(&self, name: &str) {
            self.fail_inspect.lock().unwrap().insert(name.to_string());
        }

        fn fail_rm(&self, name: &str) {
            self.fail_rm.lock().unwrap().insert(name.to_string());
        }

        fn names(&self) -> Vec<String> {
            let mut n: Vec<_> = self.containers.lock().unwrap().keys().cloned().collect();
            n.sort();
            n
        }

        fn is_running(&self, name: &str) -> bool {
            self.containers
                .lock()
                .unwrap()
                .get(name)
                .map(|c| c.running)
                .unwrap_or(false)
        }

        fn exists(&self, name: &str) -> bool {
            self.containers.lock().unwrap().contains_key(name)
        }
    }

    fn ok(output: impl Into<String>) -> ExecResult {
        ExecResult {
            ok: true,
            exit_code: 0,
            output: output.into(),
        }
    }

    fn fail(output: impl Into<String>) -> ExecResult {
        ExecResult {
            ok: false,
            exit_code: 1,
            output: output.into(),
        }
    }

    fn unquote(raw: &str) -> String {
        let t = raw.trim();
        if (t.starts_with('\'') && t.ends_with('\'')) || (t.starts_with('"') && t.ends_with('"')) {
            t[1..t.len() - 1].replace("'\\''", "'")
        } else {
            t.to_string()
        }
    }

    fn container_arg(cmd: &str) -> Option<String> {
        let parts: Vec<&str> = cmd.split_whitespace().collect();
        parts.last().map(|s| unquote(s))
    }

    #[async_trait]
    impl RemoteExecutor for FakeDocker {
        async fn exec(
            &self,
            _server_id: &str,
            _workdir: &str,
            command: &str,
            _timeout_secs: u64,
        ) -> devforge_shared::Result<ExecResult> {
            let cmd = command.trim();

            if cmd.contains("docker ps -a --filter") && cmd.contains("name=^") {
                let name = cmd
                    .split("name=^")
                    .nth(1)
                    .and_then(|s| s.split('$').next())
                    .unwrap_or("")
                    .trim_matches('\'')
                    .to_string();
                if self.fail_inspect.lock().unwrap().contains(&name) {
                    return Ok(fail("Cannot connect to the Docker daemon"));
                }
                let id = if self.exists(&name) {
                    "aabbccddeeff".to_string()
                } else {
                    String::new()
                };
                return Ok(ok(id));
            }

            if cmd.contains("traefik.enable") {
                let name = cmd
                    .split("docker inspect ")
                    .nth(1)
                    .and_then(|s| s.split(" --format").next())
                    .map(unquote)
                    .unwrap_or_default();
                if self.fail_inspect.lock().unwrap().contains(&name) {
                    return Ok(fail("Cannot connect to the Docker daemon"));
                }
                return if self.exists(&name) {
                    let routed = self
                        .containers
                        .lock()
                        .unwrap()
                        .get(&name)
                        .map(|c| c.routed)
                        .unwrap_or(false);
                    Ok(ok(if routed { "true" } else { "" }))
                } else {
                    Ok(fail("No such object"))
                };
            }

            if cmd.contains("CODE=noprobe") || cmd.contains("echo \"state=$ST") {
                let containers = self.containers.lock().unwrap();
                let hit = containers
                    .iter()
                    .filter(|(n, _)| cmd.contains(n.as_str()))
                    .max_by_key(|(n, _)| n.len());
                return match hit {
                    Some((_, c)) if c.running && c.ready => {
                        Ok(ok("state=running| ip=10.0.0.2 code=200"))
                    }
                    Some((_, c)) if c.running => Ok(ok("state=running| ip=10.0.0.2 code=502")),
                    Some(_) => Ok(ok("state=exited| ip= code=noprobe")),
                    None => Ok(ok("state=missing| ip= code=noprobe")),
                };
            }

            if cmd.contains("{{.State.Status}}") && cmd.contains(".State.Health") {
                let name = cmd
                    .split("docker inspect ")
                    .nth(1)
                    .and_then(|s| s.split(" --format").next())
                    .map(unquote)
                    .unwrap_or_default();
                if self.fail_inspect.lock().unwrap().contains(&name) {
                    return Ok(fail("Cannot connect to the Docker daemon"));
                }
                return if self.exists(&name) {
                    let ready = self
                        .containers
                        .lock()
                        .unwrap()
                        .get(&name)
                        .map(|c| c.running && c.ready)
                        .unwrap_or(false);
                    let running = self.is_running(&name);
                    Ok(ok(if running && ready {
                        "running|healthy"
                    } else if running {
                        "running|unhealthy"
                    } else {
                        "exited|"
                    }))
                } else {
                    Ok(fail("No such object"))
                };
            }

            if cmd.contains("{{.State.Running}}") {
                let name = cmd
                    .split("docker inspect ")
                    .nth(1)
                    .and_then(|s| s.split(" --format").next())
                    .map(unquote)
                    .unwrap_or_default();
                if self.fail_inspect.lock().unwrap().contains(&name) {
                    return Ok(fail("Cannot connect to the Docker daemon"));
                }
                return if self.exists(&name) {
                    Ok(ok(if self.is_running(&name) {
                        "true"
                    } else {
                        "false"
                    }))
                } else {
                    Ok(fail("No such object"))
                };
            }

            if let Some(rest) = cmd.strip_prefix("docker stop ") {
                let name = unquote(rest);
                let mut g = self.containers.lock().unwrap();
                if let Some(c) = g.get_mut(&name) {
                    c.running = false;
                    return Ok(ok(name));
                }
                return Ok(fail(format!("No such container: {name}")));
            }

            if let Some(rest) = cmd.strip_prefix("docker rm -f ") {
                let name = unquote(rest);
                if self.fail_rm.lock().unwrap().contains(&name) {
                    return Ok(fail(format!(
                        "Error response from daemon: removal of container {name} is already in progress"
                    )));
                }
                let mut g = self.containers.lock().unwrap();
                if g.remove(&name).is_some() {
                    return Ok(ok(name));
                }
                return Ok(fail(format!("No such container: {name}")));
            }

            if let Some(rest) = cmd.strip_prefix("docker rename ") {
                let mut parts = rest.split_whitespace();
                let from = unquote(parts.next().unwrap_or(""));
                let to = unquote(parts.next().unwrap_or(""));
                if self.fail_rename_from.lock().unwrap().contains(&from) {
                    return Ok(fail(format!("rename {from} refused")));
                }
                let mut g = self.containers.lock().unwrap();
                if g.contains_key(&to) {
                    return Ok(fail(format!(
                        "Error: rename {from} to {to}: name already in use"
                    )));
                }
                if let Some(c) = g.remove(&from) {
                    g.insert(to, c);
                    return Ok(ok(""));
                }
                return Ok(fail(format!("No such container: {from}")));
            }

            if cmd.starts_with("docker update --restart=") {
                let name = container_arg(cmd).unwrap_or_default();
                if self.exists(&name) {
                    return Ok(ok(name));
                }
                return Ok(fail("No such container"));
            }

            Ok(ok(""))
        }
    }

    fn logs() -> LogBuffer {
        LogBuffer::new(None)
    }

    #[tokio::test]
    async fn cutover_success_leaves_only_canonical_name() {
        let docker = FakeDocker::new();
        docker.insert("df-app", true, true);
        docker.insert("df-app-new", true, true);
        let mut logs = logs();
        assert!(
            cutover(
                docker.as_ref(),
                "default",
                "",
                "df-app",
                true,
                true,
                &mut logs
            )
            .await
        );
        assert_eq!(docker.names(), vec!["df-app".to_string()]);
        assert!(docker.is_running("df-app"));
        assert!(logs.as_str().contains("Basculement terminé"));
        assert!(logs.as_str().contains("Un seul conteneur canonique"));
    }

    #[tokio::test]
    async fn rename_nonzero_is_not_treated_as_success() {
        let docker = FakeDocker::new();
        docker.insert("df-app-new", true, true);
        docker
            .fail_rename_from
            .lock()
            .unwrap()
            .insert("df-app-new".into());
        let mut logs = logs();
        assert!(
            !cutover(
                docker.as_ref(),
                "default",
                "",
                "df-app",
                false,
                false,
                &mut logs
            )
            .await
        );
        assert!(docker.exists("df-app-new"));
        assert!(!docker.exists("df-app"));
        assert!(!logs.as_str().contains("Basculement terminé"));
        assert!(
            logs.as_str().contains("rename df-app-new refused")
                || logs.as_str().contains("Renommage")
        );
    }

    #[tokio::test]
    async fn rm_failure_is_logged_and_old_container_is_retired() {
        let docker = FakeDocker::new();
        docker.insert("df-app", true, true);
        docker.insert("df-app-new", true, true);
        docker.fail_rm("df-app");
        let mut logs = logs();
        assert!(
            cutover(
                docker.as_ref(),
                "default",
                "",
                "df-app",
                true,
                true,
                &mut logs
            )
            .await
        );
        assert!(docker.is_running("df-app"));
        assert!(!docker.exists("df-app-new"));
        assert!(docker.exists("df-app-retired"));
        assert!(!docker.is_running("df-app-retired"));
        let text = logs.as_str();
        assert!(text.contains("suppression df-app échec"), "{text}");
        assert!(text.contains("removal of container df-app"), "{text}");
        assert!(text.contains("df-app-retired"), "{text}");
        assert!(text.contains("Basculement terminé"), "{text}");
    }

    #[tokio::test]
    async fn cutover_fails_when_old_name_cannot_be_released() {
        let docker = FakeDocker::new();
        docker.insert("df-app", true, true);
        docker.insert("df-app-new", true, true);
        docker.fail_rm("df-app");
        docker
            .fail_rename_from
            .lock()
            .unwrap()
            .insert("df-app".into());
        let mut logs = logs();
        assert!(
            !cutover(
                docker.as_ref(),
                "default",
                "",
                "df-app",
                true,
                true,
                &mut logs
            )
            .await
        );
        assert!(docker.exists("df-app-new"));
        assert!(docker.is_running("df-app-new"));
        assert!(!docker.is_running("df-app"));
        assert!(!logs.as_str().contains("Basculement terminé"));
        assert!(logs.as_str().contains("occupe encore le nom de production"));
    }

    #[tokio::test]
    async fn leftover_new_is_promoted_when_canonical_is_stopped() {
        let docker = FakeDocker::new();
        docker.insert("df-app", false, true);
        docker.insert("df-app-new", true, true);
        let mut logs = logs();
        assert!(recover_leftover(docker.as_ref(), "default", "", "df-app", true, &mut logs).await);
        assert_eq!(docker.names(), vec!["df-app".to_string()]);
        assert!(docker.is_running("df-app"));
        assert!(logs.as_str().contains("version en service"));
    }

    #[tokio::test]
    async fn leftover_new_is_not_removed_when_it_is_the_only_live_version() {
        let docker = FakeDocker::new();
        docker.insert("df-app-new", true, true);
        let mut logs = logs();
        assert!(recover_leftover(docker.as_ref(), "default", "", "df-app", true, &mut logs).await);
        assert!(docker.exists("df-app"));
        assert!(docker.is_running("df-app"));
        assert!(!docker.exists("df-app-new"));
    }

    #[tokio::test]
    async fn dual_running_keeps_production_and_drops_candidate() {
        let docker = FakeDocker::new();
        docker.insert("df-pv2a8e9b75c9", true, true);
        docker.insert_routed("df-pv2a8e9b75c9-new", true, true, false);
        let mut logs = logs();
        assert!(
            recover_leftover(
                docker.as_ref(),
                "default",
                "",
                "df-pv2a8e9b75c9",
                true,
                &mut logs
            )
            .await
        );
        assert!(docker.is_running("df-pv2a8e9b75c9"));
        assert!(!docker.exists("df-pv2a8e9b75c9-new"));
        assert!(logs.as_str().contains("production conservée"));
    }

    #[tokio::test]
    async fn unlabelled_candidate_does_not_replace_running_production() {
        let docker = FakeDocker::new();
        docker.insert("df-app", true, true);
        docker.insert_routed("df-app-new", true, true, false);
        let mut logs = logs();
        assert!(recover_leftover(docker.as_ref(), "default", "", "df-app", true, &mut logs).await);
        assert!(docker.is_running("df-app"));
        assert!(!docker.exists("df-app-new"));
    }

    #[tokio::test]
    async fn unknown_inspect_does_not_delete_live_candidate() {
        let docker = FakeDocker::new();
        docker.insert("df-app-new", true, true);
        docker.fail_inspect("df-app-new");
        let mut logs = logs();
        assert!(!recover_leftover(docker.as_ref(), "default", "", "df-app", true, &mut logs).await);
        assert!(docker.exists("df-app-new"));
        assert!(docker.is_running("df-app-new"));
    }

    #[tokio::test]
    async fn unrouted_candidate_is_not_promoted_when_production_is_down() {
        let docker = FakeDocker::new();
        docker.insert("df-app", false, true);
        docker.insert_routed("df-app-new", true, true, false);
        let mut logs = logs();
        assert!(recover_leftover(docker.as_ref(), "default", "", "df-app", true, &mut logs).await);
        assert!(!docker.exists("df-app-new"));
        assert!(docker.exists("df-app"));
        assert!(!docker.is_running("df-app"));
        assert!(logs.as_str().contains("promotion refusée"));
    }

    #[tokio::test]
    async fn first_deploy_failed_healthcheck_then_next_recover_succeeds() {
        let docker = FakeDocker::new();
        docker.insert_routed("df-app-new", true, false, false);
        let mut logs = logs();
        discard_failed_candidate(docker.as_ref(), "default", "", "df-app", true, &mut logs).await;
        assert!(!docker.exists("df-app-new"));
        assert!(recover_leftover(docker.as_ref(), "default", "", "df-app", true, &mut logs).await);
    }

    #[tokio::test]
    async fn failed_healthcheck_while_production_stopped_removes_unrouted_candidate() {
        let docker = FakeDocker::new();
        docker.insert("df-app", false, true);
        docker.insert_routed("df-app-new", true, false, false);
        let mut logs = logs();
        discard_failed_candidate(docker.as_ref(), "default", "", "df-app", true, &mut logs).await;
        assert!(!docker.exists("df-app-new"));
        assert!(docker.exists("df-app"));
        assert!(!docker.is_running("df-app"));
        assert!(recover_leftover(docker.as_ref(), "default", "", "df-app", true, &mut logs).await);
    }

    #[tokio::test]
    async fn discard_keeps_routed_candidate_only_when_production_is_absent() {
        let docker = FakeDocker::new();
        docker.insert("df-app-new", true, true);
        let mut logs = logs();
        discard_failed_candidate(docker.as_ref(), "default", "", "df-app", true, &mut logs).await;
        assert!(docker.exists("df-app-new"));
        assert!(docker.is_running("df-app-new"));
    }

    #[tokio::test]
    async fn cancel_while_production_stopped_clears_unrouted_candidate() {
        let docker = FakeDocker::new();
        docker.insert("df-app", false, true);
        docker.insert_routed("df-app-new", true, true, false);
        let mut logs = logs();
        abort_candidate(docker.as_ref(), "default", "", "df-app", true, &mut logs).await;
        assert!(!docker.exists("df-app-new"));
        assert!(docker.exists("df-app"));
        assert!(recover_leftover(docker.as_ref(), "default", "", "df-app", true, &mut logs).await);
    }

    #[tokio::test]
    async fn cancel_while_production_absent_clears_unrouted_candidate() {
        let docker = FakeDocker::new();
        docker.insert_routed("df-app-new", true, true, false);
        let mut logs = logs();
        abort_candidate(docker.as_ref(), "default", "", "df-app", true, &mut logs).await;
        assert!(!docker.exists("df-app-new"));
        assert!(recover_leftover(docker.as_ref(), "default", "", "df-app", true, &mut logs).await);
    }

    #[tokio::test]
    async fn stopped_unrouted_leftover_is_removed_so_deploy_can_proceed() {
        let docker = FakeDocker::new();
        docker.insert("df-app", false, true);
        docker.insert_routed("df-app-new", false, false, false);
        let mut logs = logs();
        assert!(recover_leftover(docker.as_ref(), "default", "", "df-app", true, &mut logs).await);
        assert!(!docker.exists("df-app-new"));
        assert!(docker.exists("df-app"));
    }

    #[tokio::test]
    async fn non_traefik_failed_candidate_is_removed_on_first_deploy() {
        let docker = FakeDocker::new();
        docker.insert_routed("df-app-new", true, false, false);
        let mut logs = logs();
        discard_failed_candidate(docker.as_ref(), "default", "", "df-app", false, &mut logs).await;
        assert!(!docker.exists("df-app-new"));
    }

    #[tokio::test]
    async fn abort_does_not_kill_live_candidate_when_canonical_is_down() {
        let docker = FakeDocker::new();
        docker.insert("df-app", false, true);
        docker.insert("df-app-new", true, true);
        let mut logs = logs();
        abort_candidate(docker.as_ref(), "default", "", "df-app", true, &mut logs).await;
        assert!(docker.exists("df-app-new"));
        assert!(docker.is_running("df-app-new"));
        assert!(!docker.is_running("df-app"));
        assert!(logs.as_str().contains("conservé"));
    }

    #[tokio::test]
    async fn abort_removes_candidate_while_production_still_runs() {
        let docker = FakeDocker::new();
        docker.insert("df-app", true, true);
        docker.insert("df-app-new", true, true);
        let mut logs = logs();
        abort_candidate(docker.as_ref(), "default", "", "df-app", true, &mut logs).await;
        assert!(docker.is_running("df-app"));
        assert!(!docker.exists("df-app-new"));
    }

    #[tokio::test]
    async fn abort_unknown_production_does_not_promote_candidate() {
        let docker = FakeDocker::new();
        docker.insert("df-app", true, true);
        docker.insert("df-app-new", true, true);
        docker.fail_inspect("df-app");
        let mut logs = logs();
        abort_candidate(docker.as_ref(), "default", "", "df-app", true, &mut logs).await;
        assert!(docker.exists("df-app"));
        assert!(docker.exists("df-app-new"));
        assert!(docker.is_running("df-app-new"));
    }

    #[tokio::test]
    async fn verify_requires_routing_labels_when_asked() {
        let docker = FakeDocker::new();
        docker.insert_routed("df-app", true, true, false);
        let mut logs = logs();
        assert!(
            !verify_single_canonical(docker.as_ref(), "default", "", "df-app", true, &mut logs)
                .await
        );
        assert!(
            verify_single_canonical(docker.as_ref(), "default", "", "df-app", false, &mut logs)
                .await
        );
    }

    #[tokio::test]
    async fn non_traefik_cancel_keeps_serving_candidate_when_production_stopped() {
        let docker = FakeDocker::new();
        docker.insert("df-app", false, true);
        docker.insert_routed("df-app-new", true, true, false);
        let mut logs = logs();
        abort_candidate(docker.as_ref(), "default", "", "df-app", false, &mut logs).await;
        assert!(docker.exists("df-app-new"));
        assert!(docker.is_running("df-app-new"));
        assert!(recover_leftover(docker.as_ref(), "default", "", "df-app", false, &mut logs).await);
        assert!(docker.is_running("df-app"));
        assert!(!docker.exists("df-app-new"));
    }

    #[tokio::test]
    async fn non_traefik_cancel_keeps_serving_candidate_when_production_absent() {
        let docker = FakeDocker::new();
        docker.insert_routed("df-app-new", true, true, false);
        let mut logs = logs();
        abort_candidate(docker.as_ref(), "default", "", "df-app", false, &mut logs).await;
        assert!(docker.exists("df-app-new"));
        assert!(docker.is_running("df-app-new"));
        assert!(recover_leftover(docker.as_ref(), "default", "", "df-app", false, &mut logs).await);
        assert!(docker.is_running("df-app"));
        assert!(!docker.exists("df-app-new"));
    }

    #[tokio::test]
    async fn non_traefik_unready_leftover_is_removed_so_next_deploy_can_proceed() {
        let docker = FakeDocker::new();
        docker.insert("df-app", false, true);
        docker.insert_routed("df-app-new", true, false, false);
        let mut logs = logs();
        abort_candidate(docker.as_ref(), "default", "", "df-app", false, &mut logs).await;
        assert!(docker.exists("df-app-new"));
        assert!(recover_leftover(docker.as_ref(), "default", "", "df-app", false, &mut logs).await);
        assert!(!docker.exists("df-app-new"));
        assert!(docker.exists("df-app"));
        assert!(!docker.is_running("df-app"));
    }

    #[test]
    fn exists_cmd_quotes_container_name() {
        let cmd = exists_cmd("df-abc");
        assert!(cmd.contains("name=^df-abc$"), "{cmd}");
        let weird = exists_cmd("df abc");
        assert!(weird.contains("'name=^df abc$'"), "{weird}");
    }

    #[test]
    fn candidate_and_retired_suffixes() {
        assert_eq!(candidate_name("df-abc"), "df-abc-new");
        assert_eq!(retired_name("df-abc"), "df-abc-retired");
    }
}
