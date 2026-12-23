//! Client MCP JSON-RPC 2.0 sur stdin/stdout (transport `stdio`).

use crate::http_client::parse_remote_tools;
use crate::stdio::{container_name_for, is_stdio, plan_launch, redact_stdio_text, StdioIsolation};
use crate::{McpRemoteClient, McpServerConfig, RemoteTool};
use async_trait::async_trait;
use devforge_shared::{DevForgeError, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex, RwLock};

const STDERR_CAP: usize = 8_192;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RESTARTS: u32 = 4;

#[derive(Debug, Clone, Serialize)]
pub struct StdioRuntimeStatus {
    pub state: String,
    pub isolation: String,
    pub pid: Option<u32>,
    pub last_stderr: String,
    pub last_error: Option<String>,
    pub restarts: u32,
}

struct RingStderr {
    buf: VecDeque<u8>,
}

impl RingStderr {
    fn new() -> Self {
        Self {
            buf: VecDeque::with_capacity(STDERR_CAP),
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        for b in chunk {
            if self.buf.len() == STDERR_CAP {
                self.buf.pop_front();
            }
            self.buf.push_back(*b);
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.buf.iter().copied().collect::<Vec<_>>()).into_owned()
    }
}

struct LiveSession {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
    initialized: bool,
    isolation: String,
    container_name: Option<String>,
    stderr: Arc<Mutex<RingStderr>>,
    fingerprint: String,
}

impl LiveSession {
    async fn kill(&mut self) {
        if let Some(name) = &self.container_name {
            let _ = Command::new("docker")
                .args(["rm", "-f", name])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
        kill_child(&mut self.child).await;
    }
}

struct ServerSlot {
    session: Option<LiveSession>,
    last_error: Option<String>,
    last_stderr: String,
    isolation: String,
    restarts: u32,
    last_crash: Option<Instant>,
}

impl Default for ServerSlot {
    fn default() -> Self {
        Self {
            session: None,
            last_error: None,
            last_stderr: String::new(),
            isolation: "local".into(),
            restarts: 0,
            last_crash: None,
        }
    }
}

/// Gestionnaire de cycle de vie des serveurs MCP stdio.
#[derive(Clone)]
pub struct StdioMcpManager {
    inner: Arc<StdioMcpManagerInner>,
}

struct StdioMcpManagerInner {
    slots: Mutex<HashMap<String, Arc<Mutex<ServerSlot>>>>,
    isolation: RwLock<StdioIsolation>,
    timeout: Duration,
    docker_ok: Mutex<Option<bool>>,
}

impl Default for StdioMcpManager {
    fn default() -> Self {
        Self::new()
    }
}

impl StdioMcpManager {
    pub fn new() -> Self {
        Self::with_isolation(StdioIsolation::from_env())
    }

    pub fn with_isolation(isolation: StdioIsolation) -> Self {
        Self {
            inner: Arc::new(StdioMcpManagerInner {
                slots: Mutex::new(HashMap::new()),
                isolation: RwLock::new(isolation),
                timeout: request_timeout(),
                docker_ok: Mutex::new(None),
            }),
        }
    }

    pub fn for_tests() -> Self {
        Self::with_isolation(StdioIsolation::Local)
    }

    async fn docker_available(&self) -> bool {
        {
            let cached = self.inner.docker_ok.lock().await;
            if let Some(v) = *cached {
                return v;
            }
        }
        let ok = tokio::time::timeout(Duration::from_secs(2), async {
            Command::new("docker")
                .args(["info", "--format", "{{.ServerVersion}}"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await
                .map(|s| s.success())
                .unwrap_or(false)
        })
        .await
        .unwrap_or(false);
        *self.inner.docker_ok.lock().await = Some(ok);
        ok
    }

    async fn slot(&self, id: &str) -> Arc<Mutex<ServerSlot>> {
        let mut map = self.inner.slots.lock().await;
        map.entry(id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(ServerSlot::default())))
            .clone()
    }

    pub async fn status(&self, server: &McpServerConfig) -> StdioRuntimeStatus {
        let slot = self.slot(&server.id).await;
        let mut guard = slot.lock().await;
        let running = if let Some(session) = guard.session.as_mut() {
            match session.child.try_wait() {
                Ok(None) => true,
                Ok(Some(_)) | Err(_) => {
                    let stderr = session.stderr.lock().await.text();
                    guard.last_stderr = stderr;
                    guard.session = None;
                    false
                }
            }
        } else {
            false
        };
        let last_stderr = redact_stdio_text(&guard.last_stderr, &server.env);
        let last_error = guard
            .last_error
            .as_ref()
            .map(|e| redact_stdio_text(e, &server.env));
        StdioRuntimeStatus {
            state: if running {
                "running".into()
            } else if last_error.is_some() {
                "error".into()
            } else {
                "stopped".into()
            },
            isolation: guard.isolation.clone(),
            pid: guard.session.as_ref().and_then(|s| s.child.id()),
            last_stderr,
            last_error,
            restarts: guard.restarts,
        }
    }

    pub async fn stop(&self, id: &str) {
        let slot = {
            let mut map = self.inner.slots.lock().await;
            map.remove(id)
        };
        if let Some(slot) = slot {
            let mut guard = slot.lock().await;
            if let Some(mut session) = guard.session.take() {
                session.kill().await;
            }
        } else {
            let name = container_name_for(id);
            let _ = Command::new("docker")
                .args(["rm", "-f", &name])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
    }

    pub async fn stop_all(&self) {
        let ids: Vec<String> = self.inner.slots.lock().await.keys().cloned().collect();
        for id in ids {
            self.stop(&id).await;
        }
    }

    pub async fn on_config_changed(&self, server: &McpServerConfig) {
        if !is_stdio(server) || !server.enabled {
            self.stop(&server.id).await;
            return;
        }
        let slot = self.slot(&server.id).await;
        let mut guard = slot.lock().await;
        let fingerprint = fingerprint(server);
        let stale = guard
            .session
            .as_ref()
            .map(|s| s.fingerprint != fingerprint)
            .unwrap_or(false);
        if stale {
            if let Some(mut session) = guard.session.take() {
                session.kill().await;
            }
        }
    }

    pub async fn restart(&self, server: &McpServerConfig) -> Result<StdioRuntimeStatus> {
        self.stop(&server.id).await;
        self.ensure_session(server).await?;
        Ok(self.status(server).await)
    }

    async fn ensure_session(&self, server: &McpServerConfig) -> Result<()> {
        crate::stdio::validate_stdio_config(server).map_err(DevForgeError::Message)?;
        let slot = self.slot(&server.id).await;
        let mut guard = slot.lock().await;
        if let Some(session) = guard.session.as_mut() {
            match session.child.try_wait() {
                Ok(None) if session.fingerprint == fingerprint(server) && session.initialized => {
                    return Ok(());
                }
                Ok(None) => {}
                Ok(Some(status)) => {
                    let stderr = session.stderr.lock().await.text();
                    guard.last_stderr = stderr;
                    guard.last_error = Some(format!("processus stdio terminé ({status})"));
                    guard.session = None;
                    guard.restarts = guard.restarts.saturating_add(1);
                    guard.last_crash = Some(Instant::now());
                }
                Err(e) => {
                    guard.last_error = Some(e.to_string());
                    guard.session = None;
                }
            }
        }
        if guard.restarts > 0 {
            if guard.restarts > MAX_RESTARTS {
                return Err(DevForgeError::Message(format!(
                    "Serveur stdio {} en échec répété. {}",
                    server.name,
                    redact_stdio_text(&guard.last_stderr, &server.env)
                )));
            }
            if let Some(at) = guard.last_crash {
                let backoff = Duration::from_millis(150 * 2u64.pow(guard.restarts.min(4)));
                let elapsed = at.elapsed();
                if elapsed < backoff {
                    tokio::time::sleep(backoff - elapsed).await;
                }
            }
        }
        if let Some(mut session) = guard.session.take() {
            session.kill().await;
        }
        match spawn_session(server, self).await {
            Ok(mut session) => {
                if let Err(e) = handshake(&mut session, self.inner.timeout).await {
                    let stderr = session.stderr.lock().await.text();
                    session.kill().await;
                    guard.last_stderr = stderr.clone();
                    let msg = format!("{} {}", e, redact_stdio_text(&stderr, &server.env));
                    guard.last_error = Some(msg.clone());
                    return Err(DevForgeError::Message(redact_stdio_text(&msg, &server.env)));
                }
                guard.isolation = session.isolation.clone();
                guard.last_error = None;
                guard.session = Some(session);
                Ok(())
            }
            Err(e) => {
                guard.last_error = Some(e.to_string());
                Err(e)
            }
        }
    }

    async fn rpc(&self, server: &McpServerConfig, method: &str, params: Value) -> Result<Value> {
        self.ensure_session(server).await?;
        let slot = self.slot(&server.id).await;
        let mut guard = slot.lock().await;
        let timeout = self.inner.timeout;
        let result = {
            let session = guard
                .session
                .as_mut()
                .ok_or_else(|| DevForgeError::Message("session stdio absente".into()))?;
            match tokio::time::timeout(timeout, rpc_once(session, method, params)).await {
                Ok(r) => r,
                Err(_) => Err(DevForgeError::Message(format!(
                    "Timeout MCP stdio ({method}) après {}s",
                    timeout.as_secs()
                ))),
            }
        };
        match result {
            Ok(v) => Ok(v),
            Err(e) => {
                if let Some(session) = guard.session.as_mut() {
                    let stderr = session.stderr.lock().await.text();
                    let dead = matches!(session.child.try_wait(), Ok(Some(_)));
                    guard.last_stderr = stderr;
                    if dead {
                        if let Some(mut s) = guard.session.take() {
                            s.kill().await;
                        }
                        guard.restarts = guard.restarts.saturating_add(1);
                        guard.last_crash = Some(Instant::now());
                    }
                }
                let stderr = redact_stdio_text(&guard.last_stderr, &server.env);
                let msg = if stderr.trim().is_empty() {
                    e.to_string()
                } else {
                    format!("{e} — stderr: {stderr}")
                };
                guard.last_error = Some(msg.clone());
                Err(DevForgeError::Message(redact_stdio_text(&msg, &server.env)))
            }
        }
    }
}

fn request_timeout() -> Duration {
    std::env::var("DEVFORGE_MCP_STDIO_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or(DEFAULT_TIMEOUT)
}

fn fingerprint(server: &McpServerConfig) -> String {
    format!(
        "{}|{}|{}|{}|{:?}",
        server.command.clone().unwrap_or_default(),
        server.args.join("\u{1f}"),
        server.docker_image.clone().unwrap_or_default(),
        server.enabled,
        {
            let mut pairs: Vec<_> = server.env.iter().collect();
            pairs.sort_by(|a, b| a.0.cmp(b.0));
            pairs
                .into_iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
        }
    )
}

async fn spawn_session(server: &McpServerConfig, manager: &StdioMcpManager) -> Result<LiveSession> {
    let isolation = *manager.inner.isolation.read().await;
    let docker_ok = match isolation {
        StdioIsolation::Local => false,
        _ => manager.docker_available().await,
    };
    let workdir = std::env::temp_dir().join(format!("devforge-mcp-{}", server.id));
    let plan =
        plan_launch(server, isolation, docker_ok, workdir).map_err(DevForgeError::Message)?;
    let mut cmd = Command::new(&plan.program);
    cmd.args(&plan.args)
        .env_clear()
        .current_dir(&plan.workdir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in &plan.env {
        cmd.env(k, v);
    }
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| {
        DevForgeError::Message(format!("Impossible de lancer {} : {e}", plan.program))
    })?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| DevForgeError::Message("stdin stdio indisponible".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| DevForgeError::Message("stdout stdio indisponible".into()))?;
    let stderr_pipe = child.stderr.take();
    let stderr = Arc::new(Mutex::new(RingStderr::new()));
    if let Some(pipe) = stderr_pipe {
        let sink = stderr.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(pipe);
            let mut buf = vec![0u8; 512];
            loop {
                match tokio::io::AsyncReadExt::read(&mut reader, &mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => sink.lock().await.push(&buf[..n]),
                }
            }
        });
    }
    Ok(LiveSession {
        child,
        stdin,
        stdout: BufReader::new(stdout),
        next_id: 1,
        initialized: false,
        isolation: plan.isolation.into(),
        container_name: plan.container_name,
        stderr,
        fingerprint: fingerprint(server),
    })
}

async fn handshake(session: &mut LiveSession, timeout: Duration) -> Result<()> {
    let init = json!({
        "protocolVersion": "2025-03-26",
        "capabilities": {},
        "clientInfo": { "name": "devforge", "version": env!("CARGO_PKG_VERSION") }
    });
    tokio::time::timeout(timeout, rpc_once(session, "initialize", init))
        .await
        .map_err(|_| DevForgeError::Message("Timeout initialize MCP stdio".into()))??;
    write_notification(session, "notifications/initialized", json!({})).await?;
    session.initialized = true;
    Ok(())
}

async fn write_notification(session: &mut LiveSession, method: &str, params: Value) -> Result<()> {
    let body = json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params,
    });
    let mut line =
        serde_json::to_vec(&body).map_err(|e| DevForgeError::Message(format!("JSON-RPC: {e}")))?;
    line.push(b'\n');
    session
        .stdin
        .write_all(&line)
        .await
        .map_err(|e| DevForgeError::Message(format!("écriture stdin MCP: {e}")))?;
    session
        .stdin
        .flush()
        .await
        .map_err(|e| DevForgeError::Message(format!("flush stdin MCP: {e}")))?;
    Ok(())
}

async fn rpc_once(session: &mut LiveSession, method: &str, params: Value) -> Result<Value> {
    let id = session.next_id;
    session.next_id += 1;
    let body = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    });
    let mut line =
        serde_json::to_vec(&body).map_err(|e| DevForgeError::Message(format!("JSON-RPC: {e}")))?;
    line.push(b'\n');
    session
        .stdin
        .write_all(&line)
        .await
        .map_err(|e| DevForgeError::Message(format!("écriture stdin MCP: {e}")))?;
    session
        .stdin
        .flush()
        .await
        .map_err(|e| DevForgeError::Message(format!("flush stdin MCP: {e}")))?;

    loop {
        let mut buf = String::new();
        let n = session
            .stdout
            .read_line(&mut buf)
            .await
            .map_err(|e| DevForgeError::Message(format!("lecture stdout MCP: {e}")))?;
        if n == 0 {
            return Err(DevForgeError::Message(
                "Le serveur MCP stdio a fermé stdout.".into(),
            ));
        }
        let trimmed = buf.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        let value: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if value.get("id").is_none() {
            continue;
        }
        let matches = match value.get("id") {
            Some(Value::Number(n)) => n.as_u64() == Some(id),
            Some(Value::String(s)) => s == &id.to_string(),
            _ => false,
        };
        if !matches {
            continue;
        }
        if let Some(err) = value.get("error") {
            return Err(DevForgeError::Message(format!("MCP error: {err}")));
        }
        return Ok(value.get("result").cloned().unwrap_or(value));
    }
}

async fn kill_child(child: &mut Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        unsafe {
            libc::kill(-(pid as i32), libc::SIGTERM);
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

/// Client distant composite : HTTP/SSE ou stdio selon la config.
pub struct CompositeMcpClient {
    http: crate::HttpMcpRemoteClient,
    stdio: StdioMcpManager,
}

impl CompositeMcpClient {
    pub fn new() -> Self {
        Self {
            http: crate::HttpMcpRemoteClient::new(),
            stdio: StdioMcpManager::new(),
        }
    }

    pub fn for_tests() -> Self {
        Self {
            http: crate::HttpMcpRemoteClient::new(),
            stdio: StdioMcpManager::for_tests(),
        }
    }

    pub fn stdio(&self) -> &StdioMcpManager {
        &self.stdio
    }
}

impl Default for CompositeMcpClient {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl McpRemoteClient for CompositeMcpClient {
    async fn list_tools(&self, server: &McpServerConfig) -> Result<Vec<RemoteTool>> {
        if is_stdio(server) {
            return self.stdio.list_tools(server).await;
        }
        self.http.list_tools(server).await
    }

    async fn call_tool(
        &self,
        server: &McpServerConfig,
        tool_name: &str,
        arguments: Value,
    ) -> Result<Value> {
        if is_stdio(server) {
            return self.stdio.call_tool(server, tool_name, arguments).await;
        }
        self.http.call_tool(server, tool_name, arguments).await
    }

    async fn on_config_changed(&self, server: &McpServerConfig) {
        self.stdio.on_config_changed(server).await;
        if !is_stdio(server) {
            self.stdio.stop(&server.id).await;
        }
    }

    async fn on_removed(&self, id: &str) {
        self.stdio.stop(id).await;
    }

    async fn shutdown(&self) {
        self.stdio.stop_all().await;
    }

    async fn stdio_status(&self, server: &McpServerConfig) -> Option<StdioRuntimeStatus> {
        if is_stdio(server) {
            Some(self.stdio.status(server).await)
        } else {
            None
        }
    }

    async fn restart_stdio(&self, server: &McpServerConfig) -> Result<StdioRuntimeStatus> {
        if !is_stdio(server) {
            return Err(DevForgeError::Message(
                "Ce serveur n'utilise pas le transport stdio.".into(),
            ));
        }
        self.stdio.restart(server).await
    }
}

#[async_trait]
impl McpRemoteClient for StdioMcpManager {
    async fn list_tools(&self, server: &McpServerConfig) -> Result<Vec<RemoteTool>> {
        let result = self.rpc(server, "tools/list", json!({})).await?;
        Ok(parse_remote_tools(&result))
    }

    async fn call_tool(
        &self,
        server: &McpServerConfig,
        tool_name: &str,
        arguments: Value,
    ) -> Result<Value> {
        self.rpc(
            server,
            "tools/call",
            json!({ "name": tool_name, "arguments": arguments }),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::McpServerConfig;
    use std::path::PathBuf;

    fn mock_script() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock_stdio_mcp.py")
    }

    fn mock_server(id: &str, extra_args: &[&str]) -> McpServerConfig {
        let mut args = vec![mock_script().display().to_string()];
        args.extend(extra_args.iter().map(|s| s.to_string()));
        McpServerConfig {
            id: id.into(),
            name: "mock".into(),
            enabled: true,
            transport: "stdio".into(),
            command: Some("python3".into()),
            args,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn initialize_list_and_call_over_stdio() {
        let manager = StdioMcpManager::for_tests();
        let server = mock_server("stdio_rpc", &[]);
        let tools = manager.list_tools(&server).await.expect("tools/list");
        assert!(tools.iter().any(|t| t.name == "ping"));
        let result = manager
            .call_tool(&server, "ping", json!({}))
            .await
            .expect("tools/call");
        let text = result["content"][0]["text"].as_str().unwrap_or("");
        assert_eq!(text, "pong");
        manager.stop(&server.id).await;
    }

    #[tokio::test]
    async fn child_env_is_isolated_and_configured_env_reaches_process() {
        let manager = StdioMcpManager::for_tests();
        let mut server = mock_server("stdio_env", &["--leak-stderr"]);
        server
            .env
            .insert("API_TOKEN".into(), "configured-stdio-secret-xyz".into());
        let result = manager
            .call_tool(
                &server,
                "echo_env",
                json!({ "keys": ["API_TOKEN", "DATABASE_URL", "CARGO_MANIFEST_DIR", "PATH", "HOME"] }),
            )
            .await
            .expect("echo_env");
        let env = &result["structuredContent"];
        assert_eq!(env["API_TOKEN"], "configured-stdio-secret-xyz");
        assert_eq!(env["__has_database_url"], false);
        assert_eq!(env["__has_cargo_manifest"], false);
        assert!(env["PATH"].as_str().unwrap_or("").contains("/usr/bin"));
        let view = server.public_view().to_string();
        assert!(!view.contains("configured-stdio-secret-xyz"), "{view}");
        assert_eq!(server.public_view()["env"]["API_TOKEN"]["has_value"], true);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let status = manager.status(&server).await;
        assert!(
            !status.last_stderr.contains("configured-stdio-secret-xyz"),
            "stderr leaked secret: {}",
            status.last_stderr
        );
        manager.stop(&server.id).await;
    }

    #[tokio::test]
    async fn timeout_on_hung_server() {
        let manager = StdioMcpManager {
            inner: Arc::new(StdioMcpManagerInner {
                slots: Mutex::new(HashMap::new()),
                isolation: RwLock::new(StdioIsolation::Local),
                timeout: Duration::from_secs(1),
                docker_ok: Mutex::new(Some(false)),
            }),
        };
        let server = mock_server("stdio_hang", &["--hang"]);
        let err = manager.list_tools(&server).await.unwrap_err().to_string();
        assert!(
            err.to_ascii_lowercase().contains("timeout"),
            "expected timeout, got {err}"
        );
        manager.stop(&server.id).await;
    }

    #[tokio::test]
    async fn crash_then_restart_recovers() {
        let manager = StdioMcpManager::for_tests();
        let flag = std::env::temp_dir().join("devforge-mcp-crash-once-flag");
        let _ = std::fs::remove_file(&flag);
        let server = mock_server("stdio_crash", &["--crash-once", flag.to_str().unwrap()]);
        let first = manager.list_tools(&server).await;
        assert!(first.is_err(), "first launch should crash");
        let tools = manager
            .list_tools(&server)
            .await
            .expect("restart after crash");
        assert!(tools.iter().any(|t| t.name == "ping"));
        manager.stop(&server.id).await;
        let _ = std::fs::remove_file(&flag);
    }

    #[tokio::test]
    async fn stop_terminates_child_process() {
        let manager = StdioMcpManager::for_tests();
        let pid_file = std::env::temp_dir().join("devforge-mcp-pid-file");
        let _ = std::fs::remove_file(&pid_file);
        let server = mock_server("stdio_pid", &["--pid-file", pid_file.to_str().unwrap()]);
        manager.list_tools(&server).await.expect("start");
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        manager.stop(&server.id).await;
        tokio::time::sleep(Duration::from_millis(120)).await;
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        assert!(!alive, "child pid {pid} still alive after stop");
        let _ = std::fs::remove_file(&pid_file);
    }
}
