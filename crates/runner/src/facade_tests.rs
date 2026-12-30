use crate::docker::REGISTRATION_DELETED_ERROR;
use crate::facade::RunnerFacade;
use crate::models::ManagedRunner;
use crate::store::{MemoryRunnerStore, RunnerStore};
use async_trait::async_trait;
use devforge_deploy::{ExecResult, RemoteExecutor};
use devforge_github::{
    GitBranch, GitCompare, GitCommit, GitHubClient, GitHubFacade, GitRelease, GitRepo, GitTag,
    GitUser, PullRequest, RegistrationToken, RepoFile, RepoRunner, RepoWebhook, WorkflowJob,
    WorkflowRun,
};
use devforge_shared::{DevForgeError, Result};
use std::sync::{Arc, Mutex};

struct RecExec {
    cmds: Mutex<Vec<String>>,
    logs: String,
}

#[async_trait]
impl RemoteExecutor for RecExec {
    async fn exec(
        &self,
        _server_id: &str,
        _workdir: &str,
        command: &str,
        _timeout_secs: u64,
    ) -> Result<ExecResult> {
        self.cmds.lock().unwrap().push(command.to_string());
        let output = if command.contains("docker logs") {
            self.logs.clone()
        } else {
            String::new()
        };
        Ok(ExecResult {
            ok: true,
            exit_code: 0,
            output,
        })
    }
}

struct ListGitHub {
    list: std::result::Result<Vec<RepoRunner>, String>,
}

fn gh_off() -> DevForgeError {
    DevForgeError::Message("GitHub non configuré — connecte un token dans Settings".into())
}

#[async_trait]
impl GitHubClient for ListGitHub {
    async fn current_user(&self) -> Result<GitUser> {
        Err(gh_off())
    }
    async fn list_repos(&self) -> Result<Vec<GitRepo>> {
        Err(gh_off())
    }
    async fn list_branches(&self, _owner: &str, _repo: &str) -> Result<Vec<GitBranch>> {
        Err(gh_off())
    }
    async fn list_pull_requests(
        &self,
        _owner: &str,
        _repo: &str,
        _state: &str,
    ) -> Result<Vec<PullRequest>> {
        Err(gh_off())
    }
    async fn list_workflow_runs(
        &self,
        _owner: &str,
        _repo: &str,
        _branch: Option<&str>,
    ) -> Result<Vec<WorkflowRun>> {
        Err(gh_off())
    }
    async fn list_tags(&self, _owner: &str, _repo: &str) -> Result<Vec<GitTag>> {
        Err(gh_off())
    }
    async fn list_commits(
        &self,
        _owner: &str,
        _repo: &str,
        _branch: Option<&str>,
    ) -> Result<Vec<GitCommit>> {
        Err(gh_off())
    }
    async fn list_releases(&self, _owner: &str, _repo: &str) -> Result<Vec<GitRelease>> {
        Err(gh_off())
    }
    async fn compare(
        &self,
        _owner: &str,
        _repo: &str,
        _base: &str,
        _head: &str,
    ) -> Result<GitCompare> {
        Err(gh_off())
    }
    async fn update_ref(
        &self,
        _owner: &str,
        _repo: &str,
        _branch: &str,
        _sha: &str,
        _force: bool,
    ) -> Result<()> {
        Err(gh_off())
    }
    async fn list_dir(
        &self,
        _owner: &str,
        _repo: &str,
        _path: &str,
        _ref: Option<&str>,
    ) -> Result<Vec<(String, bool)>> {
        Err(gh_off())
    }
    async fn read_file(
        &self,
        _owner: &str,
        _repo: &str,
        _path: &str,
        _ref: Option<&str>,
    ) -> Result<Option<String>> {
        Err(gh_off())
    }
    async fn get_file(
        &self,
        _owner: &str,
        _repo: &str,
        _path: &str,
        _ref: Option<&str>,
    ) -> Result<Option<RepoFile>> {
        Err(gh_off())
    }
    async fn write_file(
        &self,
        _owner: &str,
        _repo: &str,
        _path: &str,
        _content: &str,
        _message: &str,
        _branch: Option<&str>,
        _sha: Option<&str>,
    ) -> Result<RepoFile> {
        Err(gh_off())
    }
    async fn create_registration_token(
        &self,
        _owner: &str,
        _repo: &str,
    ) -> Result<RegistrationToken> {
        Err(gh_off())
    }
    async fn list_repo_runners(&self, _owner: &str, _repo: &str) -> Result<Vec<RepoRunner>> {
        self.list
            .clone()
            .map_err(DevForgeError::Message)
    }
    async fn list_workflow_jobs(
        &self,
        _owner: &str,
        _repo: &str,
        _run_id: u64,
    ) -> Result<Vec<WorkflowJob>> {
        Err(gh_off())
    }
    async fn create_repository(
        &self,
        _name: &str,
        _description: Option<&str>,
        _private: bool,
        _auto_init: bool,
    ) -> Result<GitRepo> {
        Err(gh_off())
    }
    async fn list_webhooks(&self, _owner: &str, _repo: &str) -> Result<Vec<RepoWebhook>> {
        Err(gh_off())
    }
    async fn create_push_webhook(
        &self,
        _owner: &str,
        _repo: &str,
        _callback_url: &str,
        _secret: Option<&str>,
    ) -> Result<RepoWebhook> {
        Err(gh_off())
    }
}

fn sample_runner() -> ManagedRunner {
    ManagedRunner {
        id: "rn_test".into(),
        server_id: "default".into(),
        container_name: "github-runner-ci".into(),
        runner_name: "ci".into(),
        owner: "acme".into(),
        repo: "app".into(),
        repo_url: "https://github.com/acme/app".into(),
        image: "myoung34/github-runner:latest".into(),
        labels: "self-hosted".into(),
        network_mode: "bridge".into(),
        timezone: "UTC".into(),
        replace_existing: true,
        pull_image: true,
        volumes: vec![],
        extra_env: vec![],
        auth_mode: "registration".into(),
        enabled: true,
        project_uuid: None,
        live_state: "restarting".into(),
        live_status: "Restarting".into(),
        container_id: Some("abc".into()),
        github_status: None,
        github_busy: None,
        github_runner_id: None,
        last_synced_at: None,
        last_error: None,
        op_status: "idle".into(),
        created_at: "t".into(),
        updated_at: "t".into(),
    }
}

async fn setup(
    logs: &str,
    list: std::result::Result<Vec<RepoRunner>, String>,
) -> (RunnerFacade, Arc<MemoryRunnerStore>, Arc<RecExec>) {
    let store = Arc::new(MemoryRunnerStore::new());
    store.upsert(&sample_runner()).await.unwrap();
    let exec = Arc::new(RecExec {
        cmds: Mutex::new(Vec::new()),
        logs: logs.into(),
    });
    let github = Arc::new(GitHubFacade::new(
        Arc::new(ListGitHub { list }),
        "http",
    ));
    let facade = RunnerFacade::new(store.clone(), exec.clone(), github);
    (facade, store, exec)
}

const DELETED_LOG: &str =
    "Copying previous data\nFailed to create a session. The runner registration has been deleted from the server";

#[tokio::test]
async fn user_stop_persists_disabled_and_start_reenables() {
    let (facade, store, exec) = setup("Listening for Jobs", Ok(vec![])).await;
    facade.action("rn_test", "stop").await.unwrap();
    let stopped = store.get("rn_test").await.unwrap().unwrap();
    assert!(!stopped.enabled);
    let cmds = exec.cmds.lock().unwrap().clone();
    assert!(cmds.iter().any(|c| c.contains("docker stop")));
    assert!(cmds.iter().any(|c| c.contains("--restart='no'") || c.contains("--restart=no")));
    assert!(!cmds.iter().any(|c| c.contains("volume rm")));

    facade.action("rn_test", "start").await.unwrap();
    let started = store.get("rn_test").await.unwrap().unwrap();
    assert!(started.enabled);
}

#[tokio::test]
async fn deleted_registration_disables_and_keeps_volume() {
    let (facade, store, exec) = setup(DELETED_LOG, Ok(vec![])).await;
    let n = facade.enforce_health_once().await;
    assert_eq!(n, 1);
    let r = store.get("rn_test").await.unwrap().unwrap();
    assert!(!r.enabled);
    assert_eq!(r.last_error.as_deref(), Some(REGISTRATION_DELETED_ERROR));
    let cmds = exec.cmds.lock().unwrap().clone();
    assert!(cmds.iter().any(|c| c.contains("docker stop")));
    assert!(!cmds.iter().any(|c| c.contains("volume rm")));
}

#[tokio::test]
async fn github_api_error_does_not_disable() {
    let (facade, store, _) = setup(DELETED_LOG, Err("timeout github".into())).await;
    let n = facade.enforce_health_once().await;
    assert_eq!(n, 0);
    let r = store.get("rn_test").await.unwrap().unwrap();
    assert!(r.enabled);
    assert!(r.last_error.is_none());
}

#[tokio::test]
async fn transient_session_error_does_not_disable() {
    let (facade, store, _) = setup(
        "Failed to create a session. Http response code: ServiceUnavailable from 'POST https://pipelines.actions.githubusercontent.com'",
        Ok(vec![]),
    )
    .await;
    let n = facade.enforce_health_once().await;
    assert_eq!(n, 0);
    assert!(store.get("rn_test").await.unwrap().unwrap().enabled);
}

#[tokio::test]
async fn online_github_runner_is_not_disabled_on_stale_deleted_log() {
    let (facade, store, _) = setup(
        DELETED_LOG,
        Ok(vec![RepoRunner {
            id: 9,
            name: "ci".into(),
            status: "online".into(),
            busy: false,
            labels: vec![],
        }]),
    )
    .await;
    let n = facade.enforce_health_once().await;
    assert_eq!(n, 0);
    assert!(store.get("rn_test").await.unwrap().unwrap().enabled);
}

#[tokio::test]
async fn failed_op_status_still_quarantines_deleted_registration() {
    let (facade, store, _) = setup(DELETED_LOG, Ok(vec![])).await;
    let mut r = store.get("rn_test").await.unwrap().unwrap();
    r.op_status = "failed".into();
    store.upsert(&r).await.unwrap();
    let n = facade.enforce_health_once().await;
    assert_eq!(n, 1);
    let after = store.get("rn_test").await.unwrap().unwrap();
    assert!(!after.enabled);
    assert_eq!(after.last_error.as_deref(), Some(REGISTRATION_DELETED_ERROR));
}

#[tokio::test]
async fn stale_stopping_is_not_treated_as_in_progress() {
    let (facade, store, _) = setup(DELETED_LOG, Ok(vec![])).await;
    let mut r = store.get("rn_test").await.unwrap().unwrap();
    r.op_status = "stopping".into();
    // La sync réécrit updated_at : seul le registre en processus compte.
    r.updated_at = chrono::Utc::now().to_rfc3339();
    store.upsert(&r).await.unwrap();
    crate::active_ops::note_runner_op_started_ago(
        "rn_test",
        "github-runner-ci",
        "stopping",
        std::time::Duration::from_secs(11 * 60),
    );
    let n = facade.enforce_health_once().await;
    crate::active_ops::clear_runner_op("rn_test");
    assert_eq!(n, 1);
    assert!(!store.get("rn_test").await.unwrap().unwrap().enabled);
}

#[tokio::test]
async fn fresh_stopping_skips_quarantine() {
    let (facade, store, _) = setup(DELETED_LOG, Ok(vec![])).await;
    let mut r = store.get("rn_test").await.unwrap().unwrap();
    r.op_status = "stopping".into();
    store.upsert(&r).await.unwrap();
    crate::active_ops::note_runner_op("rn_test", "github-runner-ci", "stopping");
    let n = facade.enforce_health_once().await;
    crate::active_ops::clear_runner_op("rn_test");
    assert_eq!(n, 0);
    assert!(store.get("rn_test").await.unwrap().unwrap().enabled);
}

#[tokio::test]
async fn failed_runner_with_ci_job_failure_is_never_auto_recreated() {
    let logs = "Runner reusage is enabled\nThe runner has already been configured\n√ Connected to GitHub\nListening for Jobs\nJob CI / rust failed";
    let (facade, store, exec) = setup(logs, Ok(vec![])).await;
    let mut r = store.get("rn_test").await.unwrap().unwrap();
    r.op_status = "failed".into();
    r.live_state = "exited".into();
    store.upsert(&r).await.unwrap();
    let n = facade.self_heal_once().await;
    assert_eq!(n, 0);
    let after = store.get("rn_test").await.unwrap().unwrap();
    assert!(after.enabled);
    assert_eq!(after.op_status, "failed");
    let cmds = exec.cmds.lock().unwrap().clone();
    assert!(!cmds.iter().any(|c| c.contains("volume rm") || c.contains("docker rm")));
}

#[tokio::test]
async fn idle_runner_with_ci_job_failure_is_never_auto_recreated() {
    let logs = "The runner has already been configured\nListening for Jobs\nJob web failed";
    let (facade, store, exec) = setup(logs, Ok(vec![])).await;
    let mut r = store.get("rn_test").await.unwrap().unwrap();
    r.op_status = "idle".into();
    r.live_state = "exited".into();
    store.upsert(&r).await.unwrap();
    let n = facade.self_heal_once().await;
    assert_eq!(n, 0);
    assert!(store.get("rn_test").await.unwrap().unwrap().enabled);
    let cmds = exec.cmds.lock().unwrap().clone();
    assert!(!cmds.iter().any(|c| c.contains("volume rm") || c.contains("docker rm")));
}

#[tokio::test]
async fn offline_listed_runner_is_not_quarantined() {
    let (facade, store, _) = setup(
        DELETED_LOG,
        Ok(vec![RepoRunner {
            id: 9,
            name: "ci".into(),
            status: "offline".into(),
            busy: false,
            labels: vec![],
        }]),
    )
    .await;
    let n = facade.enforce_health_once().await;
    assert_eq!(n, 0);
    assert!(store.get("rn_test").await.unwrap().unwrap().enabled);
}

#[tokio::test]
async fn recreate_failure_keeps_previous_enabled_flag() {
    let (facade, store, _) = setup("Listening for Jobs", Ok(vec![])).await;
    let mut r = store.get("rn_test").await.unwrap().unwrap();
    r.enabled = false;
    store.upsert(&r).await.unwrap();
    facade.action("rn_test", "recreate").await.unwrap();
    for _ in 0..40 {
        let cur = store.get("rn_test").await.unwrap().unwrap();
        if cur.op_status == "failed" {
            assert!(!cur.enabled);
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("recreate did not fail as expected");
}
