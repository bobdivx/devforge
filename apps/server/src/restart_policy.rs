//! Politique `unless-stopped` et relance après reboot du démon Docker.
//!
//! Les `docker run` des apps portent déjà `--restart unless-stopped`. Les
//! conteneurs créés avant (politique `no`) restent `Exited (255)` quand le
//! nœud redémarre. Au boot, et toutes les minutes, on aligne la politique et
//! on redémarre le conteneur vivant du projet — sauf arrêt voulu
//! (`stopped` / `paused`, ou `draft` / `deploying` pour une app).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::Duration;

use devforge_cluster::NodeStatus;
use devforge_deploy::RuntimeSpec;

use crate::state::AppState;

pub const POLICY: &str = "unless-stopped";
const LOOP_SECS: u64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestartItem {
    pub name: String,
    pub should_run: bool,
    /// Runner géré : si `should_run` est faux, arrêter le conteneur (`--restart=no`).
    pub halt_when_unwanted: bool,
    /// Runner géré encore activé : backoff si crashs récents (pas le RestartCount cumulé).
    pub crash_backoff: bool,
}

impl RestartItem {
    pub fn app(name: impl Into<String>, should_run: bool) -> Self {
        Self {
            name: name.into(),
            should_run,
            halt_when_unwanted: false,
            crash_backoff: false,
        }
    }

    pub fn runner(name: impl Into<String>, enabled: bool) -> Self {
        Self {
            name: name.into(),
            should_run: enabled,
            halt_when_unwanted: true,
            crash_backoff: enabled,
        }
    }
}

/// Arrêt voulu par l'utilisateur (ou pause). On ne relance pas.
pub fn user_kept_down(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "stopped" | "paused"
    )
}

/// App à relancer : pas un brouillon, pas un déploiement en cours, pas un arrêt voulu.
pub fn app_should_run(status: &str, busy: bool) -> bool {
    if busy || user_kept_down(status) {
        return false;
    }
    !matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "draft" | "deploying"
    )
}

/// Postgres / runner : seulement l'arrêt voulu (un brouillon peut avoir une base).
pub fn service_should_run(status: &str, busy: bool) -> bool {
    !busy && !user_kept_down(status)
}

pub fn safe_container_name(name: &str) -> bool {
    let b = name.as_bytes();
    if b.is_empty() || b.len() > 128 {
        return false;
    }
    b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

pub fn reconcile_script(items: &[RestartItem]) -> String {
    let mut s = format!(
        "set +e\n\
docker info >/dev/null 2>&1 || exit 0\n\
fix() {{\n\
  n=\"$1\"\n\
  want=\"$2\"\n\
  halt=\"$3\"\n\
  backoff=\"$4\"\n\
  ids=$(docker ps -a --filter \"name=^${{n}}$\" --format '{{{{.ID}}}}' 2>/dev/null) || return 0\n\
  if [ -z \"$ids\" ]; then\n\
    if [ \"$want\" = \"1\" ]; then\n\
      cand=\"$n-new\"\n\
      cids=$(docker ps -a --filter \"name=^${{cand}}$\" --format '{{{{.ID}}}}' 2>/dev/null) || return 0\n\
      if [ -n \"$cids\" ]; then\n\
        docker update --restart={POLICY} \"$cand\" >/dev/null 2>&1 || true\n\
        crun=$(docker inspect -f '{{{{.State.Running}}}}' \"$cand\" 2>/dev/null) || return 0\n\
        if [ \"$crun\" != \"true\" ]; then\n\
          docker start \"$cand\" >/dev/null 2>&1 && echo \"started $cand\" || true\n\
        fi\n\
      fi\n\
    fi\n\
    return 0\n\
  fi\n\
  if [ \"$want\" = \"0\" ] && [ \"$halt\" = \"1\" ]; then\n\
    docker update --restart=no \"$n\" >/dev/null 2>&1 || true\n\
    run=$(docker inspect -f '{{{{.State.Running}}}}' \"$n\" 2>/dev/null) || true\n\
    st=$(docker inspect -f '{{{{.State.Status}}}}' \"$n\" 2>/dev/null) || true\n\
    if [ \"$run\" = \"true\" ] || [ \"$st\" = \"restarting\" ]; then\n\
      docker stop \"$n\" >/dev/null 2>&1 && echo \"halted $n\" || true\n\
    fi\n\
    return 0\n\
  fi\n\
  st=$(docker inspect -f '{{{{.State.Status}}}}' \"$n\" 2>/dev/null) || st=\n\
  run=$(docker inspect -f '{{{{.State.Running}}}}' \"$n\" 2>/dev/null) || run=\n\
  bdir=/tmp/devforge-runner-backoff\n\
  bf=\"$bdir/$n\"\n\
  now_s=$(date -u +%s)\n\
  if [ \"$run\" = \"true\" ]; then\n\
    pol=$(docker inspect -f '{{{{.HostConfig.RestartPolicy.Name}}}}' \"$n\" 2>/dev/null) || return 0\n\
    if [ \"$pol\" != \"{POLICY}\" ]; then\n\
      docker update --restart={POLICY} \"$n\" >/dev/null 2>&1 || true\n\
      echo \"policy $n\"\n\
    fi\n\
    started=$(docker inspect -f '{{{{.State.StartedAt}}}}' \"$n\" 2>/dev/null) || started=\n\
    st_s=$(date -u -d \"$started\" +%s 2>/dev/null || echo 0)\n\
    if [ \"$st_s\" -gt 0 ] && [ $((now_s - st_s)) -ge 90 ]; then\n\
      rm -f \"$bf\" >/dev/null 2>&1 || true\n\
    fi\n\
    return 0\n\
  fi\n\
  recent=0\n\
  start=$(docker inspect -f '{{{{.State.StartedAt}}}}' \"$n\" 2>/dev/null) || start=\n\
  fin=$(docker inspect -f '{{{{.State.FinishedAt}}}}' \"$n\" 2>/dev/null) || fin=\n\
  st_s=$(date -u -d \"$start\" +%s 2>/dev/null || echo 0)\n\
  fin_s=$(date -u -d \"$fin\" +%s 2>/dev/null || echo 0)\n\
  if [ \"$backoff\" = \"1\" ]; then\n\
    mkdir -p \"$bdir\" >/dev/null 2>&1 || true\n\
    if [ -f \"$bf\" ]; then\n\
      awk -v now=\"$now_s\" '$1 > now-600 {{ print }}' \"$bf\" > \"$bf.tmp\" 2>/dev/null && mv \"$bf.tmp\" \"$bf\" || true\n\
    fi\n\
    if [ \"$st_s\" -gt 0 ] && [ \"$fin_s\" -gt \"$st_s\" ] && [ $((fin_s - st_s)) -lt 90 ]; then\n\
      grep -qx \"$fin_s\" \"$bf\" 2>/dev/null || echo \"$fin_s\" >> \"$bf\"\n\
    fi\n\
    if [ -f \"$bf\" ]; then\n\
      recent=$(wc -l < \"$bf\" 2>/dev/null | tr -d ' ')\n\
    fi\n\
    [ -z \"$recent\" ] && recent=0\n\
  fi\n\
  if [ \"$backoff\" = \"1\" ] && [ \"$recent\" -ge 3 ] 2>/dev/null; then\n\
    docker update --restart=no \"$n\" >/dev/null 2>&1 || true\n\
    if [ \"$st\" = \"restarting\" ]; then\n\
      docker stop \"$n\" >/dev/null 2>&1 || true\n\
      echo \"backoff $n restarting recent=$recent\"\n\
      return 0\n\
    fi\n\
  else\n\
    pol=$(docker inspect -f '{{{{.HostConfig.RestartPolicy.Name}}}}' \"$n\" 2>/dev/null) || return 0\n\
    if [ \"$pol\" != \"{POLICY}\" ]; then\n\
      docker update --restart={POLICY} \"$n\" >/dev/null 2>&1 || true\n\
      echo \"policy $n\"\n\
    fi\n\
  fi\n\
  if [ \"$want\" = \"1\" ]; then\n\
    run=$(docker inspect -f '{{{{.State.Running}}}}' \"$n\" 2>/dev/null) || return 0\n\
    if [ \"$run\" != \"true\" ]; then\n\
      cids=$(docker ps -a --filter \"name=^${{n}}-new$\" --format '{{{{.ID}}}}' 2>/dev/null) || return 0\n\
      if [ -n \"$cids\" ]; then\n\
        candrun=$(docker inspect -f '{{{{.State.Running}}}}' \"$n-new\" 2>/dev/null) || return 0\n\
        if [ \"$candrun\" = \"true\" ]; then\n\
          echo \"skip $n ($n-new actif)\"\n\
          return 0\n\
        fi\n\
      fi\n\
      if [ \"$backoff\" = \"1\" ] && [ \"$recent\" -ge 3 ] 2>/dev/null; then\n\
        exp=$((recent - 3))\n\
        [ \"$exp\" -gt 5 ] && exp=5\n\
        wait=$((30 << exp))\n\
        [ \"$wait\" -gt 600 ] && wait=600\n\
        if [ \"$fin_s\" -gt 0 ] && [ $((now_s - fin_s)) -lt \"$wait\" ]; then\n\
          echo \"backoff $n wait=${{wait}}s recent=$recent\"\n\
          return 0\n\
        fi\n\
      fi\n\
      docker start \"$n\" >/dev/null 2>&1 && echo \"started $n\" || true\n\
    fi\n\
  fi\n\
}}\n"
    );
    for item in items {
        if !safe_container_name(&item.name)
            || item.name.ends_with("-new")
            || item.name.ends_with("-retired")
        {
            continue;
        }
        let want = if item.should_run { "1" } else { "0" };
        let halt = if item.halt_when_unwanted { "1" } else { "0" };
        let backoff = if item.crash_backoff { "1" } else { "0" };
        s.push_str(&format!("fix {} {want} {halt} {backoff}\n", item.name));
    }
    s.push_str(
        r#"docker ps -a --format '{{.Names}}' 2>/dev/null | while read -r n; do
  case "$n" in
    devforge-sso-*|devforge-keeper|devforge-keeper-*)
      fix "$n" 1 0 0
      ;;
  esac
done
true
"#,
    );
    s
}

fn sidecar_names(runtime_json: &str) -> Vec<String> {
    RuntimeSpec::from_json(runtime_json)
        .map(|s| s.sidecars.into_iter().map(|side| side.name).collect())
        .unwrap_or_default()
}

fn remember(
    map: &mut BTreeMap<String, BTreeMap<String, RestartItem>>,
    server: &str,
    name: &str,
    should_run: bool,
) {
    remember_item(map, server, RestartItem::app(name, should_run));
}

fn remember_item(
    map: &mut BTreeMap<String, BTreeMap<String, RestartItem>>,
    server: &str,
    item: RestartItem,
) {
    let name = item.name.as_str();
    if !safe_container_name(name) || name.ends_with("-new") || name.ends_with("-retired") {
        return;
    }
    let sid = {
        let t = server.trim();
        if t.is_empty() {
            "default"
        } else {
            t
        }
    };
    map.entry(sid.to_string())
        .or_default()
        .entry(item.name.clone())
        .and_modify(|cur| {
            cur.should_run = cur.should_run && item.should_run;
            cur.halt_when_unwanted = cur.halt_when_unwanted || item.halt_when_unwanted;
            cur.crash_backoff = cur.crash_backoff && item.crash_backoff && cur.should_run;
        })
        .or_insert(item);
}

pub fn spawn_loop(state: AppState) {
    if devforge_shared::runtime_backend::RuntimeBackend::from_env().is_kubernetes() {
        return;
    }
    tokio::spawn(async move {
        loop {
            reconcile_once(&state).await;
            tokio::time::sleep(Duration::from_secs(LOOP_SECS)).await;
        }
    });
}

pub async fn reconcile_once(state: &AppState) {
    let plan = match collect(state).await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "relance conteneurs : lecture");
            return;
        }
    };
    let mut servers: BTreeSet<String> = plan.keys().cloned().collect();
    if let Ok(nodes) = state.cluster.list_nodes().await {
        for n in nodes {
            if n.status == NodeStatus::Offline {
                continue;
            }
            servers.insert(n.id);
        }
    }
    if servers.is_empty() {
        servers.insert("default".into());
    }
    for sid in servers {
        let items: Vec<RestartItem> = plan
            .get(&sid)
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default();
        let script = reconcile_script(&items);
        match state.deploy.exec(&sid, "", &script, 120).await {
            Ok(r) => {
                let out = r.output.trim();
                if !out.is_empty() {
                    tracing::info!(node = %sid, %out, "relance conteneurs");
                }
            }
            Err(e) => tracing::warn!(node = %sid, error = %e, "relance conteneurs"),
        }
    }
}

async fn collect(
    state: &AppState,
) -> Result<BTreeMap<String, BTreeMap<String, RestartItem>>, String> {
    let mut map = BTreeMap::new();

    let projects: Vec<(i64, String, String, Option<String>, String, Option<String>)> =
        sqlx::query_as(
            r#"SELECT id, uuid, COALESCE(status, ''),
                      NULLIF(trim(COALESCE(server_id, '')), ''),
                      COALESCE(runtime_json, '{}'),
                      NULLIF(trim(COALESCE(dev_branch, '')), '')
               FROM projects"#,
        )
        .fetch_all(&state.pool)
        .await
        .map_err(|e| e.to_string())?;

    let busy_rows: Vec<(i64, String)> = sqlx::query_as(
        r#"SELECT project_id, COALESCE(environment, 'production')
           FROM deployments
           WHERE status IN ('running', 'queued', 'building', 'pending', 'deploying')"#,
    )
    .fetch_all(&state.pool)
    .await
    .map_err(|e| e.to_string())?;
    let mut busy: HashMap<i64, HashSet<String>> = HashMap::new();
    for (id, env) in busy_rows {
        busy.entry(id).or_default().insert(env);
    }

    for (id, uuid, status, server, runtime_json, dev_branch) in &projects {
        let server = server.as_deref().unwrap_or("default");
        let envs = busy.get(id);
        let prod_busy = envs.is_some_and(|s| {
            s.iter()
                .any(|e| e.eq_ignore_ascii_case("production") || e.is_empty())
        });
        let run = app_should_run(status, prod_busy);
        let app = devforge_deploy::project_container_name(uuid);
        remember(&mut map, server, &app, run);
        for side in sidecar_names(runtime_json) {
            let name = format!("{app}-{side}");
            remember(&mut map, server, &name, run);
        }
        if dev_branch.is_some() {
            let dev_busy = envs.is_some_and(|s| s.iter().any(|e| e.eq_ignore_ascii_case("dev")));
            let dev_run = app_should_run(status, dev_busy);
            let dev = crate::dev_env::dev_container_name(uuid);
            remember(&mut map, server, &dev, dev_run);
        }
    }

    let previews: Vec<(String, i32, Option<String>)> = sqlx::query_as(
        r#"SELECT r.project_uuid, r.pr_number,
                  NULLIF(trim(COALESCE(p.server_id, '')), '')
           FROM pr_previews r
           JOIN projects p ON p.uuid = r.project_uuid
           WHERE r.status = 'ready'"#,
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    for (uuid, pr, server) in previews {
        let server = server.as_deref().unwrap_or("default");
        let env = crate::pr_previews::preview_environment(i64::from(pr));
        let busy_env = projects
            .iter()
            .find(|p| p.1 == uuid)
            .is_some_and(|p| busy.get(&p.0).is_some_and(|s| s.iter().any(|e| e == &env)));
        // Une preview prête ne suit pas l'arrêt de l'app de production.
        let run = service_should_run("live", busy_env);
        let name = crate::pr_previews::preview_container_name(&uuid, i64::from(pr));
        remember(&mut map, server, &name, run);
    }

    let runners: Vec<(String, String, i64, String, String)> = sqlx::query_as(
        r#"SELECT COALESCE(NULLIF(trim(server_id), ''), 'default'),
                  container_name, COALESCE(enabled, 0),
                  COALESCE(op_status, 'idle'), COALESCE(updated_at, '')
           FROM managed_runners"#,
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    let now = chrono::Utc::now().to_rfc3339();
    for (server, name, enabled, op_status, updated_at) in runners {
        if devforge_runner::runner_recreate_blocks_reconcile(&op_status, &updated_at, &now) {
            continue;
        }
        remember_item(&mut map, &server, RestartItem::runner(name, enabled != 0));
    }

    let pgs: Vec<(String, String, String)> = sqlx::query_as(
        r#"SELECT COALESCE(NULLIF(trim(server_id), ''), 'default'),
                  resource_id, COALESCE(meta_json, '{}')
           FROM project_resource_links
           WHERE provider = 'postgres'"#,
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    for (server, container, meta_json) in pgs {
        // L'action stop n'arrête que le conteneur d'app, pas la base.
        let run = service_should_run("live", false);
        remember(&mut map, &server, &container, run);
        if let Ok(meta) = serde_json::from_str::<serde_json::Value>(&meta_json) {
            let standby_server = meta
                .get("standby_server_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if !standby_server.is_empty() && safe_container_name(&container) {
                remember(&mut map, &standby_server, &format!("{container}-ha"), run);
            }
        }
    }

    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopped_and_paused_are_not_restarted() {
        assert!(user_kept_down("stopped"));
        assert!(user_kept_down("Paused"));
        assert!(!user_kept_down("live"));
        assert!(!user_kept_down("unhealthy"));
        assert!(!user_kept_down("failed"));
        assert!(!app_should_run("stopped", false));
        assert!(!app_should_run("paused", false));
        assert!(!app_should_run("draft", false));
        assert!(!app_should_run("deploying", false));
        assert!(!app_should_run("live", true));
        assert!(app_should_run("live", false));
        assert!(app_should_run("unhealthy", false));
        assert!(app_should_run("unrouted", false));
        assert!(app_should_run("failed", false));
        assert!(service_should_run("draft", false));
        assert!(!service_should_run("stopped", false));
    }

    #[test]
    fn script_sets_policy_and_starts_only_wanted() {
        let script = reconcile_script(&[
            RestartItem::app("df-abcdef123456", true),
            RestartItem::app("df-stopped0001", false),
            RestartItem::app("df-evil;rm", true),
            RestartItem::app("df-abcdef123456-new", true),
            RestartItem::app("df-abcdef123456-retired", true),
        ]);
        assert!(script.contains("unless-stopped"));
        assert!(script.contains("docker start"));
        assert!(script.contains("fix df-abcdef123456 1 0 0"));
        assert!(script.contains("fix df-stopped0001 0 0 0"));
        assert!(!script.contains("df-evil"));
        assert!(!script.contains("fix df-abcdef123456-new"));
        assert!(!script.contains("fix df-abcdef123456-retired"));
        assert!(script.contains("devforge-sso-*"));
        assert!(script.contains("devforge-keeper"));
        assert!(script.contains("skip $n ($n-new actif)"));
        assert!(script.contains("started $cand"));
        assert!(script.contains("docker info"));
        assert!(!script.contains("|| echo false"));
    }

    #[test]
    fn does_not_revive_canonical_while_candidate_is_running() {
        let script = reconcile_script(&[RestartItem::app("df-02792add-bf8", true)]);
        assert!(script.contains("candrun=$(docker inspect -f '{{.State.Running}}' \"$n-new\""));
        assert!(script.contains("skip $n ($n-new actif)"));
        assert!(script.contains("docker start \"$n\""));
        assert!(script.contains("|| return 0"));
    }

    #[test]
    fn starts_live_candidate_when_canonical_name_is_missing() {
        let script = reconcile_script(&[RestartItem::app("df-pv2a8e9b75c9", true)]);
        assert!(script.contains("cand=\"$n-new\""));
        assert!(script.contains("docker start \"$cand\""));
        assert!(script.contains("fix df-pv2a8e9b75c9 1 0 0"));
    }

    #[test]
    fn disabled_runner_is_halted_and_crash_loop_backs_off() {
        let script = reconcile_script(&[
            RestartItem::runner("github-runner-gone", false),
            RestartItem::runner("github-runner-flaky", true),
        ]);
        assert!(script.contains("fix github-runner-gone 0 1 0"));
        assert!(script.contains("fix github-runner-flaky 1 1 1"));
        assert!(script.contains("halted $n"));
        assert!(script.contains("docker update --restart=no"));
        assert!(script.contains("backoff $n"));
        assert!(script.contains("recent="));
        assert!(script.contains("devforge-runner-backoff"));
        assert!(!script.contains("RestartCount"));
        assert!(!script.contains("/runner-state/_diag"));
        let healthy = reconcile_script(&[RestartItem::app("df-abcdef123456", true)]);
        assert!(!healthy.contains("fix df-abcdef123456 1 1"));
        assert!(healthy.contains("fix df-abcdef123456 1 0 0"));
    }
}
