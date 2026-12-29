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
pub const HEADER_TIMEOUT: Duration = Duration::from_secs(5);
pub const TUNNEL_LIFETIME: Duration = Duration::from_secs(20);
pub const CLIENT_TIMEOUT: Duration = Duration::from_secs(22);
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
const LABEL_ROLE: &str = "devforge.browser";
const LABEL_CONFIG: &str = "devforge.browser.config";
/// Version de configuration du proxy. Un conteneur dont l'étiquette diffère est recréé.
const PROXY_CONFIG_VERSION: &str = "4";
/// Sonde locale : le proxy n'écoute pas 8000, contrairement au serveur principal.
const PROXY_HEALTH_INTERVAL: &str = "10s";
const PROXY_HEALTH_TIMEOUT: &str = "3s";
const PROXY_HEALTH_RETRIES: &str = "10";
const PROXY_HEALTH_START: &str = "15s";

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
/// N'écoute que l'adresse du réseau interne, jamais 0.0.0.0.
/// Un second écouteur en loopback sert uniquement au healthcheck Docker :
/// il reste dans l'espace réseau du conteneur, sans port publié.
pub async fn serve_proxy() -> Result<(), String> {
    let bind = proxy_bind_addr().await?;
    let listener = TcpListener::bind(&bind)
        .await
        .map_err(|e| format!("Proxy navigateur : {e}"))?;
    if let Some(local) = proxy_health_loopback_bind(&bind) {
        let local_listener = TcpListener::bind(&local)
            .await
            .map_err(|e| format!("Proxy navigateur (santé locale) : {e}"))?;
        tokio::spawn(async move {
            let _ = serve_listener(local_listener, false).await;
        });
    }
    serve_listener(listener, false).await
}

/// Adresse loopback du healthcheck, sauf si le bind principal la couvre déjà.
fn proxy_health_loopback_bind(bind: &str) -> Option<String> {
    let loopback = format!("127.0.0.1:{PROXY_PORT}");
    if bind == loopback {
        None
    } else {
        Some(loopback)
    }
}

fn proxy_health_cmd() -> String {
    format!("curl -fsS --max-time 2 http://127.0.0.1:{PROXY_PORT}/health || exit 1")
}

fn proxy_is_current(inspect: &str, image_id: &str) -> bool {
    !image_id.is_empty() && inspect.trim() == format!("true {image_id} {PROXY_CONFIG_VERSION}")
}

async fn proxy_bind_addr() -> Result<String, String> {
    if let Ok(bind) = std::env::var("DEVFORGE_BROWSER_PROXY_BIND") {
        let bind = bind.trim().to_string();
        if bind.starts_with("0.0.0.0:") || bind.starts_with("[::]:") || bind == "0.0.0.0" {
            return Err("Le proxy navigateur refuse d'écouter sur toutes les interfaces.".into());
        }
        if !bind.is_empty() {
            return Ok(bind);
        }
    }
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if let Some(ip) = internal_network_ipv4() {
            return Ok(format!("{ip}:{PROXY_PORT}"));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("Adresse du réseau interne introuvable.".into())
}

/// Adresse IPv4 de l'interface qui n'a pas la route par défaut : le réseau interne.
fn internal_network_ipv4() -> Option<std::net::Ipv4Addr> {
    let default_iface = default_route_iface()?;
    iface_ipv4s()
        .into_iter()
        .find(|(name, ip)| name != &default_iface && name != "lo" && !ip.is_loopback())
        .map(|(_, ip)| ip)
}

fn default_route_iface() -> Option<String> {
    let text = std::fs::read_to_string("/proc/net/route").ok()?;
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() > 1 && cols[1] == "00000000" {
            return Some(cols[0].to_string());
        }
    }
    None
}

fn iface_ipv4s() -> Vec<(String, std::net::Ipv4Addr)> {
    let mut out = Vec::new();
    #[cfg(unix)]
    unsafe {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 {
            return out;
        }
        let mut cur = head;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null() && i32::from((*ifa.ifa_addr).sa_family) == libc::AF_INET {
                let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                let name = std::ffi::CStr::from_ptr(ifa.ifa_name)
                    .to_string_lossy()
                    .into_owned();
                out.push((name, ip));
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(head);
    }
    out
}

/// Retire les conteneurs de rendu et de sonde laissés par un arrêt ou une annulation.
/// L'identification passe par l'étiquette, pas par le préfixe du nom.
pub async fn cleanup_leftover_containers() {
    for role in ["render", "probe"] {
        let filter = format!("label={LABEL_ROLE}={role}");
        let Ok(list) = docker_output(&["ps", "-aq", "--filter", &filter]).await else {
            continue;
        };
        for id in list.lines() {
            let id = id.trim();
            if !id.is_empty() {
                let _ = docker_output(&["rm", "-fv", id]).await;
            }
        }
    }
}

/// Au démarrage : remplace un proxy déjà présent s'il est obsolète.
/// N'en crée pas s'il n'y en avait pas. Docker absent ou erreur : on continue.
pub async fn replace_obsolete_proxy_on_startup() {
    if !docker_ok().await {
        return;
    }
    let canonical = std::env::var("DEVFORGE_SELF_CONTAINER").unwrap_or_else(|_| "devforge".into());
    let canonical = canonical.trim();
    if canonical.is_empty() {
        return;
    }
    if !instance_may_replace_proxy(canonical).await {
        tracing::info!(
            "proxy navigateur : une autre instance DevForge est encore active, remplacement reporté"
        );
        return;
    }
    if !proxy_exists(PROXY_CONTAINER).await {
        return;
    }
    let Some(image) = self_image().await else {
        return;
    };
    if let Err(e) =
        maybe_replace_obsolete_proxy_at_startup(PROXY_CONTAINER, BROWSER_NETWORK, canonical, &image)
            .await
    {
        tracing::warn!(error = %e, "proxy navigateur : remplacement au démarrage ignoré");
    }
}

async fn maybe_replace_obsolete_proxy_at_startup(
    proxy: &str,
    network: &str,
    canonical: &str,
    image: &str,
) -> Result<bool, String> {
    if !instance_may_replace_proxy(canonical).await {
        return Ok(false);
    }
    replace_obsolete_proxy_if_present(proxy, network, image).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartupProxyAction {
    Skip,
    Keep,
    Replace,
}

fn startup_proxy_action(
    docker_ok: bool,
    owns_proxy: bool,
    proxy_exists: bool,
    is_current: bool,
) -> StartupProxyAction {
    if !docker_ok || !owns_proxy || !proxy_exists {
        StartupProxyAction::Skip
    } else if is_current {
        StartupProxyAction::Keep
    } else {
        StartupProxyAction::Replace
    }
}

/// Une instance candidate, retirée ou encore nommée `-old` ne touche pas au proxy partagé.
fn instance_owns_shared_proxy(
    our_name: Option<&str>,
    canonical: &str,
    sibling_running: bool,
) -> bool {
    if sibling_running {
        return false;
    }
    match our_name {
        Some(name) if name != canonical => false,
        _ => true,
    }
}

async fn instance_may_replace_proxy(canonical: &str) -> bool {
    let mut sibling_running = false;
    for suffix in ["-new", "-old", "-retired"] {
        if container_running(&format!("{canonical}{suffix}")).await {
            sibling_running = true;
            break;
        }
    }
    let our_name = our_container_name().await;
    instance_owns_shared_proxy(our_name.as_deref(), canonical, sibling_running)
}

async fn our_container_name() -> Option<String> {
    let host = std::fs::read_to_string("/etc/hostname").ok()?;
    let host = host.trim();
    if host.is_empty() {
        return None;
    }
    let name = docker_output(&["inspect", "-f", "{{.Name}}", host])
        .await
        .ok()?;
    let name = name.trim().trim_start_matches('/').to_string();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

async fn container_running(name: &str) -> bool {
    docker_output(&["inspect", "-f", "{{.State.Running}}", name])
        .await
        .map(|s| s.trim() == "true")
        .unwrap_or(false)
}

async fn proxy_exists(name: &str) -> bool {
    docker_output(&["inspect", "-f", "{{.Id}}", name])
        .await
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}

async fn proxy_inspect_line(name: &str) -> String {
    docker_output(&[
        "inspect",
        "-f",
        &format!(
            "{{{{.State.Running}}}} {{{{.Image}}}} {{{{index .Config.Labels \"{LABEL_CONFIG}\"}}}}"
        ),
        name,
    ])
    .await
    .unwrap_or_default()
}

fn proxy_container_args_named(image: &str, name: &str) -> Vec<String> {
    let mut args = proxy_container_args(image);
    if let Some(pos) = args.iter().position(|a| a == "--name") {
        if let Some(slot) = args.get_mut(pos + 1) {
            *slot = name.to_string();
        }
    }
    args
}

/// Remplace le proxy s'il existe et n'est plus à jour. Absent : ne crée rien.
async fn replace_obsolete_proxy_if_present(
    proxy: &str,
    network: &str,
    image: &str,
) -> Result<bool, String> {
    let _guard = DOCKER_SETUP.lock().await;
    if !proxy_exists(proxy).await {
        return Ok(false);
    }
    let image_id = docker_output(&["image", "inspect", "-f", "{{.Id}}", image])
        .await
        .unwrap_or_default();
    let image_id = image_id.trim().to_string();
    let inspect = proxy_inspect_line(proxy).await;
    match startup_proxy_action(true, true, true, proxy_is_current(&inspect, &image_id)) {
        StartupProxyAction::Skip | StartupProxyAction::Keep => Ok(false),
        StartupProxyAction::Replace => {
            ensure_browser_network_named(network, proxy).await?;
            let _ = docker_output(&["rm", "-fv", proxy]).await;
            let args = proxy_container_args_named(image, proxy);
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            docker_output(&arg_refs)
                .await
                .map_err(|e| format!("Proxy navigateur : {e}"))?;
            docker_output(&["network", "connect", network, proxy])
                .await
                .map_err(|e| format!("Réseau du proxy : {e}"))?;
            docker_output(&["start", proxy])
                .await
                .map_err(|e| format!("Proxy navigateur : {e}"))?;
            Ok(true)
        }
    }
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
        "--label".into(),
        format!("{LABEL_ROLE}=render"),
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
        "--tmpfs".into(),
        "/data:rw,nosuid,nodev,noexec,size=1m".into(),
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

/// Arguments `docker create` du proxy SSRF. Sortie Internet uniquement après contrôle, aucun montage.
pub fn proxy_container_args(image: &str) -> Vec<String> {
    vec![
        "create".into(),
        "--name".into(),
        PROXY_CONTAINER.into(),
        "--label".into(),
        format!("{LABEL_ROLE}=proxy"),
        "--label".into(),
        format!("{LABEL_CONFIG}={PROXY_CONFIG_VERSION}"),
        "--network".into(),
        "bridge".into(),
        "--user".into(),
        BROWSER_USER.into(),
        "--cap-drop=ALL".into(),
        "--security-opt=no-new-privileges".into(),
        "--read-only".into(),
        "--tmpfs".into(),
        "/tmp:rw,noexec,nosuid,nodev,size=16m".into(),
        "--tmpfs".into(),
        "/data:rw,nosuid,nodev,noexec,size=1m".into(),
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
        // L'image porte le healthcheck du serveur (port 8000). Le proxy le remplace.
        "--health-cmd".into(),
        proxy_health_cmd(),
        "--health-interval".into(),
        PROXY_HEALTH_INTERVAL.into(),
        "--health-timeout".into(),
        PROXY_HEALTH_TIMEOUT.into(),
        "--health-retries".into(),
        PROXY_HEALTH_RETRIES.into(),
        "--health-start-period".into(),
        PROXY_HEALTH_START.into(),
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

/// Crée le réseau interne, ou le recrée s'il n'isole pas l'hôte. Échoue si l'isolation est impossible.
pub async fn ensure_browser_network() -> Result<(), String> {
    ensure_browser_network_named(BROWSER_NETWORK, PROXY_CONTAINER).await
}

async fn ensure_browser_network_named(network: &str, proxy: &str) -> Result<(), String> {
    let version = docker_output(&["info", "--format", "{{.ServerVersion}}"])
        .await
        .unwrap_or_default();
    let want_isolated_gateway = docker_major(&version) >= 28;
    if network_is_isolated(network, want_isolated_gateway).await {
        return Ok(());
    }
    let _ = docker_output(&["rm", "-fv", proxy]).await;
    let _ = docker_output(&["network", "rm", network]).await;
    if create_browser_network(network, want_isolated_gateway)
        .await
        .is_err()
    {
        // Docker 27 refuse gateway_mode isolated : inhibit_ipv4 reste obligatoire.
        if !want_isolated_gateway || create_browser_network(network, false).await.is_err() {
            return Err("Réseau navigateur isolé impossible à créer.".into());
        }
    }
    if !network_is_isolated(network, false).await {
        let _ = docker_output(&["network", "rm", network]).await;
        return Err("Réseau navigateur sans isolation de l'hôte.".into());
    }
    if want_isolated_gateway && !network_is_isolated(network, true).await {
        // Créé sans le mode isolated alors que le démon l'annonçait : on garde inhibit_ipv4
        // seulement si le mode isolated a été refusé. Sinon on refuse.
        let opts = network_options(network).await.unwrap_or_default();
        if !opts.contains("com.docker.network.bridge.inhibit_ipv4") {
            return Err("Réseau navigateur sans isolation de l'hôte.".into());
        }
    }
    Ok(())
}

fn docker_major(version: &str) -> u32 {
    version
        .trim()
        .split('.')
        .next()
        .and_then(|part| part.parse().ok())
        .unwrap_or(0)
}

async fn network_options(network: &str) -> Result<String, String> {
    docker_output(&[
        "network",
        "inspect",
        "-f",
        "{{.Internal}} {{.EnableIPv6}} {{json .Options}}",
        network,
    ])
    .await
}

async fn network_is_isolated(network: &str, require_isolated_gateway: bool) -> bool {
    let Ok(raw) = network_options(network).await else {
        return false;
    };
    let raw = raw.trim();
    if !raw.starts_with("true false ") {
        return false;
    }
    if !raw.contains("\"com.docker.network.bridge.inhibit_ipv4\":\"true\"") {
        return false;
    }
    if require_isolated_gateway
        && !raw.contains("\"com.docker.network.bridge.gateway_mode_ipv4\":\"isolated\"")
    {
        return false;
    }
    true
}

async fn create_browser_network(network: &str, isolated_gateway: bool) -> Result<(), String> {
    let mut args = vec![
        "network",
        "create",
        "--internal",
        "--ipv6=false",
        "--driver",
        "bridge",
        "-o",
        "com.docker.network.bridge.inhibit_ipv4=true",
    ];
    if isolated_gateway {
        args.push("-o");
        args.push("com.docker.network.bridge.gateway_mode_ipv4=isolated");
    }
    args.push(network);
    docker_output(&args).await.map(|_| ())
}

async fn ensure_docker_isolation(image: &str) -> Result<(), String> {
    let _guard = DOCKER_SETUP.lock().await;
    cleanup_leftover_containers().await;
    ensure_browser_network().await?;
    let image_id = docker_output(&["image", "inspect", "-f", "{{.Id}}", image])
        .await
        .unwrap_or_default();
    let image_id = image_id.trim().to_string();
    let running_id = docker_output(&[
        "inspect",
        "-f",
        &format!(
            "{{{{.State.Running}}}} {{{{.Image}}}} {{{{index .Config.Labels \"{LABEL_CONFIG}\"}}}}"
        ),
        PROXY_CONTAINER,
    ])
    .await
    .unwrap_or_default();
    if !proxy_is_current(&running_id, &image_id) {
        let _ = docker_output(&["rm", "-fv", PROXY_CONTAINER]).await;
        let args = proxy_container_args(image);
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        docker_output(&arg_refs)
            .await
            .map_err(|e| format!("Proxy navigateur : {e}"))?;
        docker_output(&["network", "connect", BROWSER_NETWORK, PROXY_CONTAINER])
            .await
            .map_err(|e| format!("Réseau du proxy : {e}"))?;
        docker_output(&["start", PROXY_CONTAINER])
            .await
            .map_err(|e| format!("Proxy navigateur : {e}"))?;
    } else {
        let attached = docker_output(&[
            "inspect",
            "-f",
            "{{if index .NetworkSettings.Networks \"devforge-browser\"}}yes{{end}}",
            PROXY_CONTAINER,
        ])
        .await
        .unwrap_or_default();
        if attached.trim() != "yes" {
            docker_output(&["network", "connect", BROWSER_NETWORK, PROXY_CONTAINER])
                .await
                .map_err(|e| format!("Réseau du proxy : {e}"))?;
        }
    }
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
        let probe_name = format!("devforge-browser-probe-{}", uuid::Uuid::new_v4());
        let probe = docker_output(&[
            "run",
            "--name",
            &probe_name,
            "--label",
            "devforge.browser=probe",
            "--network",
            BROWSER_NETWORK,
            "--user",
            BROWSER_USER,
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--read-only",
            "--tmpfs",
            "/data:rw,nosuid,nodev,noexec,size=1m",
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
        let _ = docker_output(&["rm", "-fv", &probe_name]).await;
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
    let _cleanup = ContainerCleanup(name.clone());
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
    let _ = docker_output(&["rm", "-fv", &name]).await;
    html
}

struct ContainerCleanup(String);

impl Drop for ContainerCleanup {
    fn drop(&mut self) {
        // Le futur peut être abandonné : tuer le client Docker ne retire pas le conteneur.
        let _ = std::process::Command::new("docker")
            .args(["rm", "-fv", &self.0])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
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

async fn handle_client(client: TcpStream, allow_private: bool) -> Result<(), String> {
    match tokio::time::timeout(CLIENT_TIMEOUT, handle_client_inner(client, allow_private)).await {
        Ok(result) => result,
        Err(_) => Err("Délai du proxy dépassé.".into()),
    }
}

async fn handle_client_inner(mut client: TcpStream, allow_private: bool) -> Result<(), String> {
    let mut buf = vec![0u8; MAX_HEADER];
    let mut filled = 0usize;
    let header = async {
        loop {
            if filled == buf.len() {
                return Err("En-tête trop long.".to_string());
            }
            let n = client
                .read(&mut buf[filled..])
                .await
                .map_err(|e| e.to_string())?;
            if n == 0 {
                return Ok(false);
            }
            filled += n;
            if buf[..filled].windows(4).any(|w| w == b"\r\n\r\n") {
                return Ok(true);
            }
        }
    };
    match tokio::time::timeout(HEADER_TIMEOUT, header).await {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => return Ok(()),
        Ok(Err(e)) => return Err(e),
        Err(_) => return Err("Délai d'en-tête dépassé.".into()),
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
    let _ = tokio::time::timeout(
        TUNNEL_LIFETIME,
        tokio::io::copy_bidirectional(&mut client, &mut upstream),
    )
    .await;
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
    let _ = tokio::time::timeout(
        TUNNEL_LIFETIME,
        tokio::io::copy_bidirectional(&mut client, &mut upstream),
    )
    .await;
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
async fn serve_test_page(mut stream: tokio::net::TcpStream) {
    let mut buf = vec![0u8; 1024];
    let mut filled = 0usize;
    let read = async {
        while filled < buf.len() {
            let n = stream.read(&mut buf[filled..]).await.ok()?;
            if n == 0 {
                return None;
            }
            filled += n;
            if buf[..filled].windows(4).any(|w| w == b"\r\n\r\n") {
                return Some(());
            }
        }
        Some(())
    };
    // Un socket de préconnexion qui n'envoie rien est fermé, sans bloquer les autres.
    if tokio::time::timeout(Duration::from_secs(2), read)
        .await
        .ok()
        .flatten()
        .is_none()
    {
        return;
    }
    let body = "<!doctype html><html><body><div id=a></div><script>document.getElementById('a').textContent='RENDU_JS_OK'</script></body></html>";
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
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
        assert!(joined.contains("/data:rw,nosuid,nodev,noexec,size=1m"));
        assert!(joined.contains("devforge.browser=render"));
        let proxy = proxy_container_args("bobdivx/devforge:test").join(" ");
        assert!(proxy.contains("devforge.browser=proxy"));
        assert!(proxy.contains("devforge.browser.config=4"));
        assert!(proxy.contains("DEVFORGE_BROWSER_PROXY=1"));
        assert!(proxy.contains("--memory 128m"));
        assert!(proxy.starts_with("create "));
        assert!(proxy.contains("/data:rw,nosuid,nodev,noexec,size=1m"));
        assert!(!proxy.contains("0.0.0.0"));
        assert!(!proxy.contains("docker.sock"));
        assert!(!proxy.contains(" -v "));
        assert!(!proxy.contains(" -p "));
        assert!(!proxy.contains("--publish"));
        assert!(!proxy.contains("--network host"));
        assert!(proxy.contains("--health-cmd"));
        assert!(proxy.contains("127.0.0.1:18765/health"));
        assert!(!proxy.contains("127.0.0.1:8000"));
        assert!(!proxy.contains("/api/v1/health"));
    }

    #[test]
    fn proxy_healthcheck_stays_on_loopback_inside_the_container() {
        assert_eq!(
            proxy_health_loopback_bind("172.18.0.4:18765").as_deref(),
            Some("127.0.0.1:18765")
        );
        assert_eq!(proxy_health_loopback_bind("127.0.0.1:18765"), None);
        let cmd = proxy_health_cmd();
        assert!(cmd.contains("http://127.0.0.1:18765/health"));
        assert!(!cmd.contains("8000"));
        assert!(!cmd.contains("/api/v1/health"));
    }

    #[test]
    fn outdated_proxy_is_replaced_when_config_or_image_changes() {
        let image = "sha256:current";
        assert!(proxy_is_current(
            &format!("true {image} {PROXY_CONFIG_VERSION}"),
            image
        ));
        assert!(
            !proxy_is_current(&format!("true {image} 3"), image),
            "un proxy 2.0.309 (config 3) doit être recréé"
        );
        assert!(!proxy_is_current(
            &format!("false {image} {PROXY_CONFIG_VERSION}"),
            image
        ));
        assert!(!proxy_is_current(
            &format!("true sha256:old {PROXY_CONFIG_VERSION}"),
            image
        ));
        assert!(!proxy_is_current("", image));
        assert!(!proxy_is_current(
            &format!("true {image} {PROXY_CONFIG_VERSION}"),
            ""
        ));
    }

    #[test]
    fn startup_replaces_only_an_existing_obsolete_proxy() {
        assert_eq!(
            startup_proxy_action(false, true, true, false),
            StartupProxyAction::Skip
        );
        assert_eq!(
            startup_proxy_action(true, true, false, false),
            StartupProxyAction::Skip,
            "sans proxy existant, le démarrage n'en crée pas"
        );
        assert_eq!(
            startup_proxy_action(true, false, true, false),
            StartupProxyAction::Skip,
            "une instance candidate ou retirée ne touche pas au proxy"
        );
        assert_eq!(
            startup_proxy_action(true, true, true, true),
            StartupProxyAction::Keep
        );
        assert_eq!(
            startup_proxy_action(true, true, true, false),
            StartupProxyAction::Replace
        );
    }

    #[test]
    fn blue_green_sibling_keeps_the_shared_proxy() {
        assert!(instance_owns_shared_proxy(
            Some("devforge"),
            "devforge",
            false
        ));
        assert!(instance_owns_shared_proxy(None, "devforge", false));
        assert!(!instance_owns_shared_proxy(
            Some("devforge"),
            "devforge",
            true
        ));
        assert!(!instance_owns_shared_proxy(
            Some("devforge-new"),
            "devforge",
            false
        ));
        assert!(!instance_owns_shared_proxy(
            Some("devforge-old"),
            "devforge",
            false
        ));
        assert!(!instance_owns_shared_proxy(
            Some("devforge-retired"),
            "devforge",
            false
        ));
    }

    #[tokio::test]
    async fn proxy_health_endpoint_answers_ok() {
        let text = proxy_reply(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert!(text.contains("200"), "{text}");
        assert!(text.contains("ok"), "{text}");
    }

    #[test]
    fn limits_are_explicit() {
        assert_eq!(MAX_CONCURRENT_RENDERS, 1);
        assert_eq!(MAX_TEXT_CHARS, 16_000);
        assert_eq!(MAX_HTML_BYTES, 2_000_000);
        assert_eq!(BROWSER_MEMORY, "512m");
        assert_eq!(HEADER_TIMEOUT, Duration::from_secs(5));
        assert_eq!(TUNNEL_LIFETIME, Duration::from_secs(20));
        assert_eq!(CLIENT_TIMEOUT, Duration::from_secs(22));
    }

    #[tokio::test]
    async fn proxy_closes_a_client_that_never_finishes_headers() {
        let addr = proxy_for_test(false).await.unwrap();
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"GET http://example.com/ HTTP/1.1\r\n")
            .await
            .unwrap();
        let mut buf = [0u8; 16];
        let read = tokio::time::timeout(
            HEADER_TIMEOUT + Duration::from_secs(2),
            stream.read(&mut buf),
        )
        .await;
        assert!(read.is_ok(), "le proxy doit fermer un en-tête inachevé");
    }

    #[tokio::test]
    async fn browser_network_cannot_reach_a_host_listener() {
        if !docker_ok().await {
            return;
        }
        let network = format!("devforge-browser-nettest-{}", uuid::Uuid::new_v4());
        let proxy = format!("devforge-browser-proxytest-{}", uuid::Uuid::new_v4());
        ensure_browser_network_named(&network, &proxy)
            .await
            .expect("réseau isolé de test");
        let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let host_ip = host_ipv4().expect("adresse hôte");
        let gateway = browser_network_gateway(&network)
            .await
            .expect("passerelle calculée du réseau navigateur");
        let port_s = port.to_string();
        for target in [host_ip.as_str(), gateway.as_str()] {
            let name = format!("devforge-browser-hostprobe-{}", uuid::Uuid::new_v4());
            let output = docker_output(&[
                "run",
                "--name",
                &name,
                "--label",
                "devforge.browser.test=probe",
                "--network",
                &network,
                "busybox:1.36",
                "sh",
                "-c",
                &format!("echo PROBE_RAN; nc -w 2 -z {target} {port_s}; echo NC:$?"),
            ])
            .await
            .unwrap_or_else(|e| panic!("la sonde {name} n'a pas tourné : {e}"));
            let _ = docker_output(&["rm", "-fv", &name]).await;
            assert!(
                output.contains("PROBE_RAN"),
                "la sonde n'a pas confirmé son exécution : {output}"
            );
            assert!(
                output.contains("NC:") && !output.contains("NC:0"),
                "un conteneur du réseau navigateur a joint {target}:{port} : {output}"
            );
        }
        assert!(
            listener.accept().is_err(),
            "le service hôte a reçu une connexion depuis le réseau navigateur"
        );
        let _ = docker_output(&["network", "rm", &network]).await;
    }

    #[tokio::test]
    async fn docker_records_proxy_healthcheck_and_rejects_old_config() {
        if !docker_ok().await {
            return;
        }
        let image = "busybox:1.36";
        if docker_output(&["image", "inspect", image]).await.is_err()
            && docker_output(&["pull", image]).await.is_err()
        {
            return;
        }

        let old_name = format!("devforge-browser-proxyold-{}", uuid::Uuid::new_v4());
        docker_output(&[
            "create",
            "--name",
            &old_name,
            "--label",
            &format!("{LABEL_ROLE}=proxy"),
            "--label",
            &format!("{LABEL_CONFIG}=3"),
            image,
            "sleep",
            "60",
        ])
        .await
        .expect("création de l'ancien proxy factice");
        docker_output(&["start", &old_name])
            .await
            .expect("démarrage de l'ancien proxy factice");
        let old_inspect = docker_output(&[
            "inspect",
            "-f",
            &format!(
                "{{{{.State.Running}}}} {{{{.Image}}}} {{{{index .Config.Labels \"{LABEL_CONFIG}\"}}}}"
            ),
            &old_name,
        ])
        .await
        .unwrap_or_default();
        let old_image = docker_output(&["inspect", "-f", "{{.Image}}", &old_name])
            .await
            .unwrap_or_default();
        let _ = docker_output(&["rm", "-fv", &old_name]).await;
        assert!(
            old_inspect.trim().starts_with("true "),
            "l'ancien proxy doit être démarré pour tester la config : {old_inspect}"
        );
        assert!(
            old_inspect.trim().ends_with(" 3"),
            "l'ancien proxy doit porter la config 3 : {old_inspect}"
        );
        assert!(
            !proxy_is_current(&old_inspect, old_image.trim()),
            "un proxy démarré en config 3 doit être remplacé : {old_inspect}"
        );

        let new_name = format!("devforge-browser-proxynew-{}", uuid::Uuid::new_v4());
        let mut args = proxy_container_args(image);
        if let Some(pos) = args.iter().position(|a| a == "--name") {
            args[pos + 1] = new_name.clone();
        }
        args.retain(|a| a != "--pull=never");
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        docker_output(&arg_refs)
            .await
            .unwrap_or_else(|e| panic!("création du proxy de test : {e}"));
        let health = docker_output(&[
            "inspect",
            "-f",
            "{{json .Config.Healthcheck.Test}}",
            &new_name,
        ])
        .await
        .unwrap_or_default();
        let published = docker_output(&[
            "inspect",
            "-f",
            "{{json .HostConfig.PortBindings}} {{json .NetworkSettings.Ports}}",
            &new_name,
        ])
        .await
        .unwrap_or_default();
        let _ = docker_output(&["rm", "-fv", &new_name]).await;
        assert!(
            health.contains("18765/health"),
            "healthcheck proxy inattendu : {health}"
        );
        assert!(
            !health.contains("8000") && !health.contains("/api/v1/health"),
            "le proxy ne doit plus hériter du healthcheck serveur : {health}"
        );
        assert!(
            !published.contains("18765") && !published.contains("8000"),
            "aucun port du proxy ne doit être publié : {published}"
        );
    }

    #[tokio::test]
    async fn startup_replaces_a_running_obsolete_proxy_and_leaves_absence_alone() {
        if !docker_ok().await {
            return;
        }
        let image = "busybox:1.36";
        if docker_output(&["image", "inspect", image]).await.is_err()
            && docker_output(&["pull", image]).await.is_err()
        {
            return;
        }

        let missing = format!("devforge-browser-proxymiss-{}", uuid::Uuid::new_v4());
        let network_miss = format!("devforge-browser-netmiss-{}", uuid::Uuid::new_v4());
        let created = replace_obsolete_proxy_if_present(&missing, &network_miss, image)
            .await
            .expect("absence de proxy");
        assert!(!created, "le démarrage ne doit pas créer un proxy absent");
        assert!(
            !proxy_exists(&missing).await,
            "aucun proxy ne doit apparaître s'il n'y en avait pas"
        );

        let proxy = format!("devforge-browser-proxystart-{}", uuid::Uuid::new_v4());
        let network = format!("devforge-browser-netstart-{}", uuid::Uuid::new_v4());
        docker_output(&[
            "create",
            "--name",
            &proxy,
            "--label",
            &format!("{LABEL_ROLE}=proxy"),
            "--label",
            &format!("{LABEL_CONFIG}=3"),
            image,
            "sleep",
            "60",
        ])
        .await
        .expect("ancien proxy de démarrage");
        docker_output(&["start", &proxy])
            .await
            .expect("démarrage de l'ancien proxy");
        let before = proxy_inspect_line(&proxy).await;
        assert!(
            before.trim().starts_with("true ") && before.trim().ends_with(" 3"),
            "précondition : proxy démarré en config 3 : {before}"
        );

        let replaced = replace_obsolete_proxy_if_present(&proxy, &network, image)
            .await
            .unwrap_or_else(|e| panic!("remplacement au démarrage : {e}"));
        let after = proxy_inspect_line(&proxy).await;
        let health = docker_output(&["inspect", "-f", "{{json .Config.Healthcheck.Test}}", &proxy])
            .await
            .unwrap_or_default();
        let _ = docker_output(&["rm", "-fv", &proxy]).await;
        let _ = docker_output(&["network", "rm", &network]).await;
        assert!(
            replaced,
            "un proxy config 3 doit être remplacé au démarrage"
        );
        assert!(
            after.contains(&format!(" {PROXY_CONFIG_VERSION}")),
            "le proxy recréé doit porter la config courante : {after}"
        );
        assert!(
            health.contains("18765/health") && !health.contains("/api/v1/health"),
            "healthcheck après remplacement : {health}"
        );
    }

    #[tokio::test]
    async fn startup_leaves_proxy_when_blue_green_sibling_is_running() {
        if !docker_ok().await {
            return;
        }
        let image = "busybox:1.36";
        if docker_output(&["image", "inspect", image]).await.is_err()
            && docker_output(&["pull", image]).await.is_err()
        {
            return;
        }

        let canonical = format!("df006bg{}", uuid::Uuid::new_v4().simple());
        let sibling = format!("{canonical}-new");
        let proxy = format!("devforge-browser-proxybg-{}", uuid::Uuid::new_v4());
        docker_output(&["create", "--name", &sibling, image, "sleep", "60"])
            .await
            .expect("candidat blue-green");
        docker_output(&["start", &sibling])
            .await
            .expect("démarrage du candidat");
        docker_output(&[
            "create",
            "--name",
            &proxy,
            "--label",
            &format!("{LABEL_CONFIG}=3"),
            image,
            "sleep",
            "60",
        ])
        .await
        .expect("proxy pendant bascule");
        docker_output(&["start", &proxy])
            .await
            .expect("démarrage du proxy pendant bascule");

        let sibling_running = container_running(&sibling).await;
        let before = proxy_inspect_line(&proxy).await;
        let replaced =
            maybe_replace_obsolete_proxy_at_startup(&proxy, BROWSER_NETWORK, &canonical, image)
                .await
                .unwrap_or_else(|e| panic!("démarrage pendant bascule : {e}"));
        let after = proxy_inspect_line(&proxy).await;
        let _ = docker_output(&["rm", "-fv", &proxy]).await;
        let _ = docker_output(&["rm", "-fv", &sibling]).await;
        assert!(sibling_running, "le candidat blue-green doit tourner");
        assert!(
            !replaced,
            "pendant une bascule, le proxy partagé ne doit pas être remplacé"
        );
        assert_eq!(
            before.trim(),
            after.trim(),
            "le proxy ne doit pas être remplacé tant qu'un candidat tourne"
        );
        assert!(after.trim().ends_with(" 3"), "{after}");
    }

    async fn browser_network_gateway(network: &str) -> Option<String> {
        let subnet = docker_output(&[
            "network",
            "inspect",
            "-f",
            "{{(index .IPAM.Config 0).Subnet}}",
            network,
        ])
        .await
        .ok()?;
        let subnet = subnet.trim();
        let (base, _) = subnet.split_once('/')?;
        let mut octets: Vec<u8> = base
            .split('.')
            .filter_map(|part| part.parse().ok())
            .collect();
        if octets.len() != 4 {
            return None;
        }
        octets[3] = 1;
        Some(format!(
            "{}.{}.{}.{}",
            octets[0], octets[1], octets[2], octets[3]
        ))
    }

    fn host_ipv4() -> Option<String> {
        iface_ipv4s()
            .into_iter()
            .find(|(name, ip)| name != "lo" && !ip.is_loopback() && !ip.is_unspecified())
            .map(|(_, ip)| ip.to_string())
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
    async fn silent_preconnect_does_not_block_the_test_page() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    serve_test_page(stream).await;
                });
            }
        });
        let _silent = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
        client
            .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut buf = vec![0u8; 512];
        let n = tokio::time::timeout(Duration::from_secs(3), client.read(&mut buf))
            .await
            .expect("la page doit répondre malgré une préconnexion silencieuse")
            .unwrap();
        let text = String::from_utf8_lossy(&buf[..n]);
        assert!(text.contains("RENDU_JS_OK"), "{text}");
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
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                // Une connexion par tâche : un préconnect silencieux ne doit pas
                // bloquer la requête suivante.
                tokio::spawn(async move {
                    serve_test_page(stream).await;
                });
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
