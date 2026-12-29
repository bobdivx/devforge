//! Bascule blue-green : un seul conteneur au nom canonique sert le hostname.
//!
//! Le candidat tourne sous `{name}-new` jusqu’à la bascule. L’ancien conteneur
//! n’est retiré du nom de production qu’après arrêt ; s’il ne peut pas être
//! supprimé, il est renommé `{name}-retired`, privé de restart, et ne doit
//! plus revenir dans le trafic.

use crate::docker::{self, ReadyProbe};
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
        "docker ps -a --filter name=^{}$ --format '{{{{.ID}}}}'",
        name
    )
}

fn running_cmd(name: &str) -> String {
    format!(
        "docker inspect {} --format '{{{{.State.Running}}}}'",
        sh(name)
    )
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

pub async fn container_exists(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
) -> bool {
    match exec(executor, server, workdir, &exists_cmd(name), 10).await {
        Ok(r) => r.ok && looks_like_container_id(&r.output),
        Err(_) => false,
    }
}

pub async fn container_running(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
) -> bool {
    match exec(executor, server, workdir, &running_cmd(name), 10).await {
        Ok(r) if r.ok => r.output.trim().eq_ignore_ascii_case("true"),
        _ => false,
    }
}

async fn container_ready(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    network: Option<&str>,
    port: u16,
) -> bool {
    if !container_running(executor, server, workdir, name).await {
        return false;
    }
    let Some(net) = network.filter(|n| !n.is_empty()) else {
        return true;
    };
    let Some(probe) = docker::docker_http_probe(name, net, port, "/") else {
        return true;
    };
    match exec(executor, server, workdir, &probe, 20).await {
        Ok(r) => matches!(
            docker::classify_ready_probe(&r.output),
            ReadyProbe::Ready | ReadyProbe::NotFound | ReadyProbe::NoProbe
        ),
        Err(_) => true,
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
    if !container_exists(executor, server, workdir, name).await {
        return true;
    }
    if !container_running(executor, server, workdir, name).await {
        disable_restart(executor, server, workdir, name, logs).await;
        return true;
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
    stopped || !container_running(executor, server, workdir, name).await
}

async fn remove_container(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    logs: &mut LogBuffer,
) -> bool {
    if !container_exists(executor, server, workdir, name).await {
        return true;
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
    !container_exists(executor, server, workdir, name).await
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
    if !container_exists(executor, server, workdir, name).await {
        return true;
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
    if container_exists(executor, server, workdir, &retired).await {
        let _ = stop_container(executor, server, workdir, &retired, logs).await;
        let _ = remove_container(executor, server, workdir, &retired, logs).await;
    }
    if container_exists(executor, server, workdir, &retired).await {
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
    if renamed && !container_exists(executor, server, workdir, name).await {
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
    if !container_exists(executor, server, workdir, &cand).await {
        return container_running(executor, server, workdir, name).await;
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
    container_exists(executor, server, workdir, name).await
        && !container_exists(executor, server, workdir, &cand).await
}

/// Vrai si le nom canonique tourne, le candidat a disparu, et aucun `-retired`
/// n’est en cours d’exécution.
pub async fn verify_single_canonical(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    logs: &mut LogBuffer,
) -> bool {
    let cand = candidate_name(name);
    let retired = retired_name(name);
    let canonical_running = container_running(executor, server, workdir, name).await;
    let cand_left = container_exists(executor, server, workdir, &cand).await;
    let retired_running = container_running(executor, server, workdir, &retired).await;
    if canonical_running && !cand_left && !retired_running {
        logs.push_str(&format!(
            "[blue-green] ✅ Un seul conteneur canonique en service : {name}\n"
        ));
        true
    } else {
        logs.push_str(&format!(
            "[blue-green] ❌ État post-bascule invalide : canonique_running={canonical_running} candidat_présent={cand_left} retired_running={retired_running}\n"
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
    if verify_single_canonical(executor, server, workdir, name, logs).await {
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
    if !container_exists(executor, server, workdir, &retired).await {
        return;
    }
    if container_running(executor, server, workdir, &retired).await {
        logs.push_str(&format!(
            "[blue-green] Conteneur retiré {retired} encore actif — arrêt\n"
        ));
        let _ = stop_container(executor, server, workdir, &retired, logs).await;
    } else {
        disable_restart(executor, server, workdir, &retired, logs).await;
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
    network: Option<&str>,
    port: u16,
    logs: &mut LogBuffer,
) -> bool {
    cleanup_retired(executor, server, workdir, name, logs).await;

    let cand = candidate_name(name);
    if !container_exists(executor, server, workdir, &cand).await {
        return true;
    }

    let cand_running = container_running(executor, server, workdir, &cand).await;
    let prod_exists = container_exists(executor, server, workdir, name).await;
    let prod_running = prod_exists && container_running(executor, server, workdir, name).await;

    if !cand_running {
        logs.push_str(&format!(
            "[blue-green] Candidat résiduel {cand} arrêté — suppression\n"
        ));
        return remove_container(executor, server, workdir, &cand, logs).await;
    }

    if prod_running {
        let cand_ready = container_ready(executor, server, workdir, &cand, network, port).await;
        if !cand_ready {
            logs.push_str(&format!(
                "[blue-green] Candidat résiduel {cand} non prêt — suppression, {name} reste en service\n"
            ));
            return remove_container(executor, server, workdir, &cand, logs).await;
        }
        logs.push_str(&format!(
            "[blue-green] Reprise d’une bascule inachevée : {cand} et {name} sont tous deux actifs\n"
        ));
    } else {
        logs.push_str(&format!(
            "[blue-green] {cand} sert encore le trafic — promotion vers {name} avant le nouveau déploiement\n"
        ));
    }

    if prod_exists && !release_canonical_name(executor, server, workdir, name, logs).await {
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
    verify_single_canonical(executor, server, workdir, name, logs).await
}

/// Annulation d’une bascule en cours : ne supprime `-new` que si le nom
/// canonique sert encore. Sinon `-new` est la version vivante.
pub async fn abort_candidate(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    logs: &mut LogBuffer,
) {
    let cand = candidate_name(name);
    if !container_exists(executor, server, workdir, &cand).await {
        return;
    }
    let prod_running = container_running(executor, server, workdir, name).await;
    if prod_running {
        logs.push_str(&format!(
            "[blue-green] Annulation : suppression du candidat {cand}\n"
        ));
        let _ = remove_container(executor, server, workdir, &cand, logs).await;
        return;
    }
    logs.push_str(&format!(
        "[blue-green] Annulation : {cand} est la version en service — conservation\n"
    ));
    let _ = recover_leftover(executor, server, workdir, name, None, 0, logs).await;
}

/// Retire un candidat dont le healthcheck a échoué, sans toucher à la prod.
pub async fn discard_failed_candidate(
    executor: &dyn RemoteExecutor,
    server: &str,
    workdir: &str,
    name: &str,
    logs: &mut LogBuffer,
) {
    let cand = candidate_name(name);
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
    }

    struct FakeDocker {
        containers: Mutex<HashMap<String, Ctr>>,
        fail_rm: Mutex<HashSet<String>>,
        fail_rename_from: Mutex<HashSet<String>>,
    }

    impl FakeDocker {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                containers: Mutex::new(HashMap::new()),
                fail_rm: Mutex::new(HashSet::new()),
                fail_rename_from: Mutex::new(HashSet::new()),
            })
        }

        fn insert(&self, name: &str, running: bool, ready: bool) {
            self.containers
                .lock()
                .unwrap()
                .insert(name.to_string(), Ctr { running, ready });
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

            if cmd.contains("docker ps -a --filter name=^") {
                let name = cmd
                    .split("name=^")
                    .nth(1)
                    .and_then(|s| s.split('$').next())
                    .unwrap_or("")
                    .to_string();
                let id = if self.exists(&name) {
                    "aabbccddeeff".to_string()
                } else {
                    String::new()
                };
                return Ok(ok(id));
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

            if cmd.contains("{{.State.Running}}") {
                let name = cmd
                    .split("docker inspect ")
                    .nth(1)
                    .and_then(|s| s.split(" --format").next())
                    .map(unquote)
                    .unwrap_or_default();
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
        assert!(cutover(docker.as_ref(), "default", "", "df-app", true, &mut logs).await);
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
        assert!(!cutover(docker.as_ref(), "default", "", "df-app", false, &mut logs).await);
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
        assert!(cutover(docker.as_ref(), "default", "", "df-app", true, &mut logs).await);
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
        assert!(!cutover(docker.as_ref(), "default", "", "df-app", true, &mut logs).await);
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
        assert!(
            recover_leftover(
                docker.as_ref(),
                "default",
                "",
                "df-app",
                None,
                80,
                &mut logs
            )
            .await
        );
        assert_eq!(docker.names(), vec!["df-app".to_string()]);
        assert!(docker.is_running("df-app"));
        assert!(logs.as_str().contains("sert encore le trafic"));
    }

    #[tokio::test]
    async fn leftover_new_is_not_removed_when_it_is_the_only_live_version() {
        let docker = FakeDocker::new();
        docker.insert("df-app-new", true, true);
        let mut logs = logs();
        assert!(
            recover_leftover(
                docker.as_ref(),
                "default",
                "",
                "df-app",
                None,
                80,
                &mut logs
            )
            .await
        );
        assert!(docker.exists("df-app"));
        assert!(docker.is_running("df-app"));
        assert!(!docker.exists("df-app-new"));
    }

    #[tokio::test]
    async fn dual_running_ready_candidate_finishes_cutover() {
        let docker = FakeDocker::new();
        docker.insert("df-pv2a8e9b75c9", true, true);
        docker.insert("df-pv2a8e9b75c9-new", true, true);
        let mut logs = logs();
        assert!(
            recover_leftover(
                docker.as_ref(),
                "default",
                "",
                "df-pv2a8e9b75c9",
                None,
                80,
                &mut logs
            )
            .await
        );
        assert!(docker.is_running("df-pv2a8e9b75c9"));
        assert!(!docker.exists("df-pv2a8e9b75c9-new"));
        assert!(logs.as_str().contains("bascule inachevée"));
    }

    #[tokio::test]
    async fn unready_leftover_candidate_is_removed_while_prod_runs() {
        let docker = FakeDocker::new();
        docker.insert("df-app", true, true);
        docker.insert("df-app-new", true, false);
        let mut logs = logs();
        assert!(
            recover_leftover(
                docker.as_ref(),
                "default",
                "",
                "df-app",
                Some("devforge"),
                80,
                &mut logs
            )
            .await
        );
        assert!(docker.is_running("df-app"));
        assert!(!docker.exists("df-app-new"));
    }

    #[tokio::test]
    async fn abort_does_not_kill_live_candidate_when_canonical_is_down() {
        let docker = FakeDocker::new();
        docker.insert("df-app", false, true);
        docker.insert("df-app-new", true, true);
        let mut logs = logs();
        abort_candidate(docker.as_ref(), "default", "", "df-app", &mut logs).await;
        assert!(docker.is_running("df-app"));
        assert!(!docker.exists("df-app-new"));
        assert!(logs.as_str().contains("version en service"));
    }

    #[tokio::test]
    async fn abort_removes_candidate_while_production_still_runs() {
        let docker = FakeDocker::new();
        docker.insert("df-app", true, true);
        docker.insert("df-app-new", true, true);
        let mut logs = logs();
        abort_candidate(docker.as_ref(), "default", "", "df-app", &mut logs).await;
        assert!(docker.is_running("df-app"));
        assert!(!docker.exists("df-app-new"));
    }

    #[test]
    fn candidate_and_retired_suffixes() {
        assert_eq!(candidate_name("df-abc"), "df-abc-new");
        assert_eq!(retired_name("df-abc"), "df-abc-retired");
    }
}
