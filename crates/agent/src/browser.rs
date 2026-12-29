//! Navigateur headless pour lire une page après JavaScript.
//!
//! En production Docker, Chromium tourne dans un conteneur éphémère séparé :
//! utilisateur non privilégié, capacités retirées, aucun montage hôte, racine
//! en lecture seule, plafonds mémoire/CPU/pids. Ce conteneur n'est branché que
//! sur un réseau interne, sans route vers le LAN ni l'hôte. Sa seule sortie est
//! un proxy SSRF, lui aussi sans montage. Chaque requête, redirection,
//! sous-ressource et websocket est résolue puis épinglée. Pas de cookie, pas de
//! profil persistant, jamais `--no-sandbox`.

use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

use crate::web::{self, pin_public_target, MAX_TEXT_CHARS};

pub const RENDER_TIMEOUT: Duration = Duration::from_secs(15);
pub const MAX_HTML_BYTES: usize = 2_000_000;
pub const MAX_PROXY_BODY: usize = 2_000_000;
pub const MAX_PROXY_CONNECTIONS: usize = 48;
pub const MAX_CONCURRENT_RENDERS: usize = 1;
pub const BROWSER_MEMORY: &str = "512m";
pub const BROWSER_CPUS: &str = "1";
pub const BROWSER_PIDS: &str = "256";
const PROXY_MEMORY: &str = "128m";
const PROXY_PORT: u16 = 18765;
const BROWSER_NETWORK: &str = "devforge-browser";
const PROXY_CONTAINER: &str = "devforge-browser-proxy";
const BROWSER_USER: &str = "10001:10001";
const MAX_HEADER: usize = 16_384;

static RENDERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DOCKER_SETUP: Mutex<()> = Mutex::const_new(());

struct RenderGuard;

impl Drop for RenderGuard {
    fn drop(&mut self) {
        RENDERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

async fn try_render_slot() -> Result<RenderGuard, String> {
    let start = std::time::Instant::now();
    loop {
        let prev = RENDERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if prev < MAX_CONCURRENT_RENDERS {
            return Ok(RenderGuard);
        }
        RENDERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        if start.elapsed() > Duration::from_secs(20) {
            return Err("Navigateur occupé, réessaie.".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub fn browser_binary() -> Option<PathBuf> {
    if let Ok(raw) = std::env::var("DEVFORGE_CHROMIUM") {
        let p = PathBuf::from(raw.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    for name in [
        "chromium",
        "chromium-browser",
        "google-chrome",
        "google-chrome-stable",
    ] {
        if let Ok(path) = which(name) {
            return Some(path);
        }
    }
    None
}

fn which(name: &str) -> Result<PathBuf, ()> {
    let path = std::env::var_os("PATH").ok_or(())?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(())
}

pub fn unavailable_message() -> &'static str {
    "Navigateur headless indisponible sur cette installation. La page a été lue sans exécuter JavaScript."
}

/// Boucle du proxy SSRF. Utilisée par le conteneur proxy, sans base ni volume.
pub async fn serve_proxy() -> Result<(), String> {
    let bind = std::env::var("DEVFORGE_BROWSER_PROXY_BIND")
        .unwrap_or_else(|_| format!("0.0.0.0:{PROXY_PORT}"));
    let listener = TcpListener::bind(&bind)
        .await
        .map_err(|e| format!("Proxy navigateur : {e}"))?;
    serve_listener(listener, false).await
}

/// Lit le DOM après JavaScript. `allow_private` est réservé aux tests.
pub async fn render_page(raw: &str, allow_private: bool) -> Result<Value, String> {
    let _slot = try_render_slot().await?;
    let (url, _) = pin_public_target(raw, allow_private).await?;
    let html = if !allow_private && docker_isolation_ready().await {
        dump_dom_docker(&url).await?
    } else if local_browser_allowed() {
        let bin = browser_binary().ok_or_else(|| unavailable_message().to_string())?;
        let proxy = GuardProxy::start("127.0.0.1:0", allow_private).await?;
        let profile = tempfile_dir()?;
        let html = dump_dom_local(&bin, &url, &proxy, &profile).await;
        let _ = std::fs::remove_dir_all(&profile);
        html?
    } else {
        return Err(unavailable_message().into());
    };
    if html.len() > MAX_HTML_BYTES {
        return Err("Sortie du navigateur trop volumineuse.".into());
    }
    let text_full = web::html_to_text(&html);
    let (text, truncated) = clip(&text_full, MAX_TEXT_CHARS);
    let title = web::extract_title(&html);
    Ok(json!({
        "ok": true,
        "url": raw,
        "final_url": url.as_str(),
        "rendered": true,
        "javascript": "DOM lu après JavaScript, via un navigateur isolé sans profil ni identifiants.",
        "title": title,
        "text": text,
        "text_truncated": truncated,
    }))
}

fn seccomp_profile_path() -> PathBuf {
    // Le client Docker lit ce fichier dans le conteneur DevForge et l'envoie au démon.
    let path = std::env::temp_dir().join("devforge-chromium-seccomp.json");
    let _ = std::fs::write(&path, include_str!("../seccomp/chromium.json"));
    path
}

fn local_browser_allowed() -> bool {
    // Root voit le socket Docker et /data. Chromium ne doit pas y tourner.
    !running_as_root() && browser_binary().is_some()
}

fn running_as_root() -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

fn chromium_args(
    url: &url::Url,
    proxy: &str,
    profile: &str,
    resolver_exclude: &str,
) -> Vec<String> {
    vec![
        "--headless=new".into(),
        "--disable-gpu".into(),
        "--disable-dev-shm-usage".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-extensions".into(),
        "--disable-background-networking".into(),
        "--disable-sync".into(),
        "--disable-default-apps".into(),
        "--disable-component-update".into(),
        "--mute-audio".into(),
        "--incognito".into(),
        "--disk-cache-size=1".into(),
        "--media-cache-size=1".into(),
        "--js-flags=--max-old-space-size=256".into(),
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".into(),
        format!("--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE {resolver_exclude}"),
        format!("--proxy-server=http://{proxy}"),
        "--proxy-bypass-list=<-loopback>".into(),
        format!("--user-data-dir={profile}"),
        "--virtual-time-budget=8000".into(),
        "--dump-dom".into(),
        url.as_str().to_string(),
    ]
}

/// Arguments `docker run` du conteneur Chromium. Aucun montage, réseau interne seulement.
pub fn browser_container_args(image: &str, name: &str, url: &url::Url) -> Vec<String> {
    let proxy = format!("{PROXY_CONTAINER}:{PROXY_PORT}");
    let mut args = vec![
        "run".into(),
        "--rm".into(),
        "--name".into(),
        name.into(),
        "--network".into(),
        BROWSER_NETWORK.into(),
        "--user".into(),
        BROWSER_USER.into(),
        "--cap-drop=ALL".into(),
        "--security-opt=no-new-privileges".into(),
        // Le profil Docker par défaut n'autorise unshare/clone d'espaces de noms
        // qu'avec CAP_SYS_ADMIN. Le profil fourni les autorise sans cette capacité,
        // pour que le bac à sable Chromium démarre en utilisateur non privilégié.
        "--security-opt".into(),
        format!("seccomp={}", seccomp_profile_path().display()),
        "--read-only".into(),
        "--tmpfs".into(),
        "/tmp:rw,nosuid,nodev,size=256m,mode=1777".into(),
        "--memory".into(),
        BROWSER_MEMORY.into(),
        "--memory-swap".into(),
        BROWSER_MEMORY.into(),
        "--cpus".into(),
        BROWSER_CPUS.into(),
        "--pids-limit".into(),
        BROWSER_PIDS.into(),
        "--shm-size=128m".into(),
        "--pull=never".into(),
        "-e".into(),
        "HOME=/tmp".into(),
        "--entrypoint".into(),
        "/usr/bin/chromium".into(),
        image.into(),
    ];
    args.extend(chromium_args(url, &proxy, "/tmp/profile", PROXY_CONTAINER));
    args
}

/// Arguments du proxy SSRF. Sortie Internet uniquement après contrôle, aucun montage.
pub fn proxy_container_args(image: &str) -> Vec<String> {
    vec![
        "run".into(),
        "-d".into(),
        "--name".into(),
        PROXY_CONTAINER.into(),
        "--user".into(),
        BROWSER_USER.into(),
        "--cap-drop=ALL".into(),
        "--security-opt=no-new-privileges".into(),
        "--read-only".into(),
        "--tmpfs".into(),
        "/tmp:rw,noexec,nosuid,nodev,size=16m".into(),
        "--memory".into(),
        PROXY_MEMORY.into(),
        "--memory-swap".into(),
        PROXY_MEMORY.into(),
        "--cpus".into(),
        "0.5".into(),
        "--pids-limit".into(),
        "64".into(),
        "--pull=never".into(),
        "-e".into(),
        "DEVFORGE_BROWSER_PROXY=1".into(),
        "-e".into(),
        format!("DEVFORGE_BROWSER_PROXY_BIND=0.0.0.0:{PROXY_PORT}"),
        image.into(),
    ]
}

async fn docker_isolation_ready() -> bool {
    if std::env::var("DEVFORGE_BROWSER_ISOLATION").ok().as_deref() == Some("local") {
        return false;
    }
    docker_ok().await && self_image().await.is_some()
}

async fn docker_ok() -> bool {
    docker_output(&["info", "--format", "{{.ServerVersion}}"])
        .await
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}

async fn self_image() -> Option<String> {
    if let Ok(image) = std::env::var("DEVFORGE_BROWSER_IMAGE") {
        let image = image.trim().to_string();
        if !image.is_empty() && image_present(&image).await {
            return Some(image);
        }
    }
    let name = std::env::var("DEVFORGE_SELF_CONTAINER").unwrap_or_else(|_| "devforge".into());
    let image = docker_output(&["inspect", "-f", "{{.Config.Image}}", name.trim()])
        .await
        .ok()?;
    let image = image.trim().to_string();
    if image.is_empty() || !image_present(&image).await {
        return None;
    }
    Some(image)
}

async fn image_present(image: &str) -> bool {
    docker_output(&["image", "inspect", "-f", "{{.Id}}", image])
        .await
        .is_ok()
}

async fn docker_output(args: &[&str]) -> Result<String, String> {
    let output = tokio::time::timeout(
        Duration::from_secs(20),
        tokio::process::Command::new("docker")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output(),
    )
    .await
    .map_err(|_| "Délai Docker dépassé.".to_string())?
    .map_err(|e| format!("Docker : {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(err.chars().take(240).collect());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn ensure_docker_isolation(image: &str) -> Result<(), String> {
    let _guard = DOCKER_SETUP.lock().await;
    if docker_output(&["network", "inspect", "-f", "{{.Internal}}", BROWSER_NETWORK])
        .await
        .ok()
        .as_deref()
        .map(str::trim)
        != Some("true")
    {
        let _ = docker_output(&["network", "rm", BROWSER_NETWORK]).await;
        docker_output(&[
            "network",
            "create",
            "--internal",
            "--driver",
            "bridge",
            BROWSER_NETWORK,
        ])
        .await
        .map_err(|e| format!("Réseau navigateur : {e}"))?;
    }
    let running = docker_output(&[
        "inspect",
        "-f",
        "{{.State.Running}} {{.Config.Image}}",
        PROXY_CONTAINER,
    ])
    .await
    .unwrap_or_default();
    let want = format!("true {image}");
    if running.trim() != want {
        let _ = docker_output(&["rm", "-f", PROXY_CONTAINER]).await;
        let args = proxy_container_args(image);
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        docker_output(&arg_refs)
            .await
            .map_err(|e| format!("Proxy navigateur : {e}"))?;
    }
    let _ = docker_output(&["network", "connect", BROWSER_NETWORK, PROXY_CONTAINER]).await;
    wait_proxy_ready().await
}

async fn wait_proxy_ready() -> Result<(), String> {
    // DevForge n'est pas sur le réseau interne : la sonde part d'un conteneur jetable
    // qui n'a, lui non plus, aucune route hors de ce réseau.
    let image = self_image()
        .await
        .ok_or_else(|| "Image du navigateur introuvable.".to_string())?;
    let start = std::time::Instant::now();
    let target = format!("http://{PROXY_CONTAINER}:{PROXY_PORT}/");
    while start.elapsed() < Duration::from_secs(8) {
        let probe = docker_output(&[
            "run",
            "--rm",
            "--network",
            BROWSER_NETWORK,
            "--user",
            BROWSER_USER,
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--pull=never",
            "--entrypoint",
            "/usr/bin/curl",
            &image,
            "-sS",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
            "--max-time",
            "2",
            &format!("{target}health"),
        ])
        .await;
        if probe.as_deref().map(str::trim) == Ok("200") {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Err("Proxy navigateur injoignable.".into())
}

async fn dump_dom_docker(url: &url::Url) -> Result<String, String> {
    let image = self_image()
        .await
        .ok_or_else(|| unavailable_message().to_string())?;
    ensure_docker_isolation(&image).await?;
    let name = format!("devforge-browser-{}", uuid::Uuid::new_v4());
    let args = browser_container_args(&image, &name, url);
    let mut child = tokio::process::Command::new("docker")
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Navigateur : {e}"))?;
    let html = read_dump(&mut child).await;
    let _ = docker_output(&["rm", "-f", &name]).await;
    html
}

async fn dump_dom_local(
    bin: &Path,
    url: &url::Url,
    proxy: &GuardProxy,
    profile: &Path,
) -> Result<String, String> {
    let args = chromium_args(
        url,
        &proxy.addr.to_string(),
        &profile.display().to_string(),
        "127.0.0.1",
    );
    let mut child = tokio::process::Command::new(bin)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Navigateur : {e}"))?;
    read_dump(&mut child).await
}

async fn read_dump(child: &mut tokio::process::Child) -> Result<String, String> {
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Sortie du navigateur indisponible.".to_string())?;
    let mut stderr = child.stderr.take();
    let mut raw_html = Vec::new();
    let mut overflow = false;
    let read = async {
        let mut tmp = [0u8; 8192];
        loop {
            let n = stdout.read(&mut tmp).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            if raw_html.len() + n > MAX_HTML_BYTES {
                overflow = true;
                break;
            }
            raw_html.extend_from_slice(&tmp[..n]);
            if raw_html
                .windows(7)
                .any(|w| w.eq_ignore_ascii_case(b"</html>"))
            {
                break;
            }
        }
        Ok::<(), String>(())
    };
    let read_result = tokio::time::timeout(RENDER_TIMEOUT, read).await;
    let _ = child.kill().await;
    if read_result.is_err() {
        let mut err = Vec::new();
        if let Some(stderr) = stderr.as_mut() {
            let _ = stderr.read_to_end(&mut err).await;
        }
        let tail: String = String::from_utf8_lossy(&err)
            .chars()
            .rev()
            .take(240)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(format!("Délai du navigateur dépassé. {tail}"));
    }
    read_result.map_err(|_| "Délai du navigateur dépassé.".to_string())??;
    if overflow {
        return Err("Sortie du navigateur trop volumineuse.".into());
    }
    if raw_html.is_empty() {
        let mut err = Vec::new();
        if let Some(stderr) = stderr.as_mut() {
            let _ = stderr.read_to_end(&mut err).await;
        }
        let tail: String = String::from_utf8_lossy(&err)
            .chars()
            .rev()
            .take(180)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(format!("Le navigateur n'a pas rendu la page. {tail}"));
    }
    Ok(String::from_utf8_lossy(&raw_html).into_owned())
}

fn tempfile_dir() -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("devforge-browser-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn clip(s: &str, max: usize) -> (String, bool) {
    if s.chars().count() <= max {
        (s.to_string(), false)
    } else {
        (s.chars().take(max).collect(), true)
    }
}

struct GuardProxy {
    addr: SocketAddr,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl GuardProxy {
    async fn start(bind: &str, allow_private: bool) -> Result<Self, String> {
        let listener = TcpListener::bind(bind).await.map_err(|e| e.to_string())?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let (stop, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let _ = serve_listener_until(listener, allow_private, rx).await;
        });
        Ok(Self {
            addr,
            stop: Some(stop),
        })
    }
}

impl Drop for GuardProxy {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

async fn serve_listener(listener: TcpListener, allow_private: bool) -> Result<(), String> {
    let (_stop, rx) = tokio::sync::oneshot::channel::<()>();
    // Garder l'émetteur vivant : sa destruction arrêterait la boucle tout de suite.
    std::mem::forget(_stop);
    serve_listener_until(listener, allow_private, rx).await
}

async fn serve_listener_until(
    listener: TcpListener,
    allow_private: bool,
    mut stop: tokio::sync::oneshot::Receiver<()>,
) -> Result<(), String> {
    let active = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    loop {
        tokio::select! {
            _ = &mut stop => break,
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { break };
                let n = active.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if n >= MAX_PROXY_CONNECTIONS {
                    active.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    continue;
                }
                let active = active.clone();
                tokio::spawn(async move {
                    let _ = handle_client(stream, allow_private).await;
                    active.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                });
            }
        }
    }
    Ok(())
}

async fn handle_client(mut client: TcpStream, allow_private: bool) -> Result<(), String> {
    let mut buf = vec![0u8; MAX_HEADER];
    let mut filled = 0usize;
    loop {
        if filled == buf.len() {
            return Err("En-tête trop long.".into());
        }
        let n = client
            .read(&mut buf[filled..])
            .await
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        filled += n;
        if buf[..filled].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let header_end = buf[..filled]
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 4)
        .ok_or_else(|| "En-tête incomplet.".to_string())?;
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let request = lines.next().unwrap_or("");
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    if method.eq_ignore_ascii_case("GET") && target == "/health" {
        let _ = client
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
            .await;
        return Ok(());
    }
    if method.eq_ignore_ascii_case("CONNECT") {
        if target.contains("://") {
            refuse(&mut client).await;
            return Ok(());
        }
        return tunnel_connect(client, target, allow_private).await;
    }
    let url = if target.contains("://") {
        target.to_string()
    } else {
        let host = head
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("host:"))
            .and_then(|l| l.split_once(':').map(|(_, v)| v.trim()))
            .unwrap_or("");
        format!("http://{host}{target}")
    };
    if !http_url(&url) {
        refuse(&mut client).await;
        return Ok(());
    }
    if websocket_upgrade(&head) {
        return tunnel_http(
            client,
            method,
            &url,
            &head,
            &buf[header_end..filled],
            allow_private,
        )
        .await;
    }
    forward_http(
        client,
        method,
        &url,
        &head,
        &buf[header_end..filled],
        allow_private,
    )
    .await
}

fn http_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn websocket_upgrade(head: &str) -> bool {
    let mut upgrade = false;
    let mut connection = false;
    for line in head.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("upgrade:") && lower.contains("websocket") {
            upgrade = true;
        }
        if lower.starts_with("connection:") && lower.contains("upgrade") {
            connection = true;
        }
    }
    upgrade && connection
}

async fn refuse(client: &mut TcpStream) {
    let _ = client
        .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
        .await;
}

async fn tunnel_connect(
    mut client: TcpStream,
    target: &str,
    allow_private: bool,
) -> Result<(), String> {
    let (host, port) = split_host_port(target)?;
    let pinned = match pin_connect(&host, port, allow_private).await {
        Ok(addr) => addr,
        Err(_) => {
            refuse(&mut client).await;
            return Ok(());
        }
    };
    let mut upstream = TcpStream::connect(pinned)
        .await
        .map_err(|_| "Connexion refusée.".to_string())?;
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await
        .map_err(|e| e.to_string())?;
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

async fn tunnel_http(
    mut client: TcpStream,
    method: &str,
    url: &str,
    head: &str,
    rest: &[u8],
    allow_private: bool,
) -> Result<(), String> {
    if !method.eq_ignore_ascii_case("GET") {
        refuse(&mut client).await;
        return Ok(());
    }
    let (parsed, addrs) = match pin_public_target(url, allow_private).await {
        Ok(v) => v,
        Err(_) => {
            refuse(&mut client).await;
            return Ok(());
        }
    };
    let mut addr = addrs[0];
    addr.set_port(parsed.port_or_known_default().unwrap_or(80));
    let mut upstream = match TcpStream::connect(addr).await {
        Ok(s) => s,
        Err(_) => {
            refuse(&mut client).await;
            return Ok(());
        }
    };
    let path = match parsed.query() {
        Some(q) => format!("{}?{q}", parsed.path()),
        None => parsed.path().to_string(),
    };
    let mut out = format!("GET {path} HTTP/1.1\r\n");
    for line in head.lines().skip(1) {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("proxy-connection:")
            || lower.starts_with("cookie:")
            || lower.starts_with("authorization:")
        {
            continue;
        }
        if !line.is_empty() {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    out.push_str("\r\n");
    upstream
        .write_all(out.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    if !rest.is_empty() {
        upstream.write_all(rest).await.map_err(|e| e.to_string())?;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

async fn pin_connect(host: &str, port: u16, allow_private: bool) -> Result<SocketAddr, String> {
    let probe = format!("https://{host}/");
    let (_, addrs) = pin_public_target(&probe, allow_private).await?;
    let mut addr = *addrs
        .first()
        .ok_or_else(|| "Hôte introuvable.".to_string())?;
    addr.set_port(port);
    // Seconde résolution juste avant la connexion : un DNS rebinding doit encore être public.
    let (_, again) = pin_public_target(&probe, allow_private).await?;
    if again.iter().any(|a| a.ip() != addr.ip()) && !allow_private {
        for a in &again {
            if !web::ip_is_public(a.ip()) {
                return Err("Adresse privée, locale ou de métadonnées refusée.".into());
            }
        }
    }
    if !allow_private && !web::ip_is_public(addr.ip()) {
        return Err("Adresse privée, locale ou de métadonnées refusée.".into());
    }
    Ok(addr)
}

async fn forward_http(
    mut client: TcpStream,
    method: &str,
    url: &str,
    head: &str,
    rest: &[u8],
    allow_private: bool,
) -> Result<(), String> {
    if !matches!(method, "GET" | "HEAD" | "POST") {
        let _ = client
            .write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n")
            .await;
        return Ok(());
    }
    let (parsed, addrs) = match pin_public_target(url, allow_private).await {
        Ok(v) => v,
        Err(_) => {
            refuse(&mut client).await;
            return Ok(());
        }
    };
    let mut addr = addrs[0];
    addr.set_port(parsed.port_or_known_default().unwrap_or(80));
    if parsed.scheme() == "https" {
        // Le proxy HTTP simple ne termine pas TLS. Chrome utilise CONNECT pour https.
        let _ = client
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await;
        return Ok(());
    }
    let mut upstream = TcpStream::connect(addr)
        .await
        .map_err(|_| "Connexion refusée.".to_string())?;
    let path = match parsed.query() {
        Some(q) => format!("{}?{q}", parsed.path()),
        None => parsed.path().to_string(),
    };
    let mut out = format!("{method} {path} HTTP/1.1\r\n");
    for line in head.lines().skip(1) {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("proxy-connection:") || lower.starts_with("connection:") {
            continue;
        }
        if lower.starts_with("cookie:") || lower.starts_with("authorization:") {
            continue;
        }
        if !line.is_empty() {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    out.push_str("Connection: close\r\n\r\n");
    upstream
        .write_all(out.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    if !rest.is_empty() {
        upstream.write_all(rest).await.map_err(|e| e.to_string())?;
    }
    let mut body = Vec::new();
    let mut tmp = [0u8; 8192];
    loop {
        let n = upstream.read(&mut tmp).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if body.len() + n > MAX_PROXY_BODY {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    client.write_all(&body).await.map_err(|e| e.to_string())?;
    Ok(())
}

fn split_host_port(target: &str) -> Result<(String, u16), String> {
    if let Some(rest) = target.strip_prefix('[') {
        let (host, port) = rest
            .split_once("]:")
            .ok_or_else(|| "CONNECT invalide.".to_string())?;
        let port = port.parse().map_err(|_| "Port invalide.".to_string())?;
        return Ok((host.to_string(), port));
    }
    let (host, port) = target
        .rsplit_once(':')
        .ok_or_else(|| "CONNECT invalide.".to_string())?;
    let port = port.parse().map_err(|_| "Port invalide.".to_string())?;
    Ok((host.to_string(), port))
}

/// Démarre seulement le proxy, pour les tests SSRF sans Chrome.
pub async fn proxy_for_test(allow_private: bool) -> Result<SocketAddr, String> {
    let proxy = GuardProxy::start("127.0.0.1:0", allow_private).await?;
    let addr = proxy.addr;
    std::mem::forget(proxy);
    Ok(addr)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn proxy_reply(request: &[u8]) -> String {
        let addr = proxy_for_test(false).await.unwrap();
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream.write_all(request).await.unwrap();
        let mut buf = vec![0u8; 512];
        let n = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut buf))
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or(0);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }

    #[tokio::test]
    async fn proxy_refuses_loopback_connect() {
        let text = proxy_reply(b"CONNECT 127.0.0.1:9 HTTP/1.1\r\nHost: 127.0.0.1:9\r\n\r\n").await;
        assert!(
            !text.contains("200"),
            "le proxy ne doit pas ouvrir un tunnel local : {text}"
        );
    }

    #[tokio::test]
    async fn proxy_refuses_loopback_http() {
        let text = proxy_reply(b"GET http://127.0.0.1/ HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
        assert!(text.contains("403"), "{text}");
        assert!(!text.contains("root:"), "{text}");
    }

    #[tokio::test]
    async fn proxy_refuses_websocket_ssrf() {
        let text = proxy_reply(
            b"GET http://127.0.0.1/socket HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
        )
        .await;
        assert!(
            !text.contains("101"),
            "le proxy ne doit pas ouvrir un websocket local : {text}"
        );
        let connect =
            proxy_reply(b"CONNECT 127.0.0.1:9 HTTP/1.1\r\nHost: 127.0.0.1:9\r\n\r\n").await;
        assert!(
            !connect.contains("200"),
            "un websocket wss local doit être refusé : {connect}"
        );
    }

    #[tokio::test]
    async fn proxy_refuses_file_and_chrome_schemes() {
        let file = proxy_reply(b"GET file:///etc/passwd HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert!(!file.contains("root:"), "{file}");
        assert!(file.contains("403") || file.is_empty(), "{file}");
        let chrome = proxy_reply(b"GET chrome://settings HTTP/1.1\r\nHost: settings\r\n\r\n").await;
        assert!(chrome.contains("403") || chrome.is_empty(), "{chrome}");
    }

    #[test]
    fn missing_browser_has_a_clear_message() {
        assert!(unavailable_message().contains("sans exécuter JavaScript"));
    }

    #[test]
    fn container_args_isolate_without_disabling_sandbox() {
        let url = url::Url::parse("https://example.com/").unwrap();
        let args = browser_container_args("bobdivx/devforge:test", "devforge-browser-test", &url);
        let joined = args.join(" ");
        assert!(joined.contains("--network devforge-browser"));
        assert!(joined.contains("--user 10001:10001"));
        assert!(joined.contains("--cap-drop=ALL"));
        assert!(joined.contains("--security-opt=no-new-privileges"));
        assert!(joined.contains("seccomp="));
        assert!(joined.contains("HOME=/tmp"));
        assert!(!joined.contains("seccomp=unconfined"));
        assert!(joined.contains("--read-only"));
        assert!(joined.contains("--memory 512m"));
        assert!(joined.contains("--memory-swap 512m"));
        assert!(joined.contains("--cpus 1"));
        assert!(joined.contains("--pids-limit 256"));
        assert!(joined.contains("--proxy-bypass-list=<-loopback>"));
        assert!(joined.contains("--proxy-server=http://devforge-browser-proxy:18765"));
        assert!(!joined.contains("--no-sandbox"));
        assert!(!joined.contains("docker.sock"));
        assert!(!joined.contains(" -v "));
        assert!(!joined.contains("--privileged"));
        assert!(!joined.contains("--network host"));
        let proxy = proxy_container_args("bobdivx/devforge:test").join(" ");
        assert!(proxy.contains("DEVFORGE_BROWSER_PROXY=1"));
        assert!(proxy.contains("--memory 128m"));
        assert!(!proxy.contains("docker.sock"));
        assert!(!proxy.contains(" -v "));
    }

    #[test]
    fn limits_are_explicit() {
        assert_eq!(MAX_CONCURRENT_RENDERS, 1);
        assert_eq!(MAX_TEXT_CHARS, 16_000);
        assert_eq!(MAX_HTML_BYTES, 2_000_000);
        assert_eq!(BROWSER_MEMORY, "512m");
    }

    #[tokio::test]
    async fn public_policy_refuses_loopback_render() {
        let err = render_page("http://127.0.0.1:9/", false).await.unwrap_err();
        assert!(
            err.contains("refus") || err.contains("publique") || err.contains("privée"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn render_refuses_non_http_schemes() {
        for raw in [
            "file:///etc/passwd",
            "chrome://settings",
            "ws://example.com/",
        ] {
            let err = render_page(raw, false).await.unwrap_err();
            assert!(
                err.contains("http") || err.contains("refus") || err.contains("publique"),
                "{raw}: {err}"
            );
        }
    }

    #[tokio::test]
    async fn renders_javascript_on_a_local_page() {
        if !local_browser_allowed() {
            return;
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let body = "<!doctype html><html><body><div id=a></div><script>document.getElementById('a').textContent='RENDU_JS_OK'</script></body></html>";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        });
        let url = format!("http://{addr}/");
        let rendered = render_page(&url, true)
            .await
            .unwrap_or_else(|e| panic!("rendu local ({:?}): {e}", browser_binary()));
        let text = rendered["text"].as_str().unwrap_or("");
        assert!(text.contains("RENDU_JS_OK"), "{rendered}");
    }
}
