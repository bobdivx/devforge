//! Navigateur headless isolé pour lire une page après JavaScript.
//!
//! Chrome ne sort que par un proxy local. Chaque requête, redirection, sous-ressource
//! et websocket est résolue puis épinglée : adresses privées, locales et métadonnées
//! refusées, y compris en cas de DNS rebinding. Pas de cookie, pas de profil persistant.

use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::web::{self, pin_public_target, MAX_TEXT_CHARS};

pub const RENDER_TIMEOUT: Duration = Duration::from_secs(15);
pub const MAX_PROXY_BODY: usize = 2_000_000;
pub const MAX_PROXY_CONNECTIONS: usize = 48;
const MAX_HEADER: usize = 16_384;

static RENDERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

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
        if prev == 0 {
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

/// Lit le DOM après JavaScript. `allow_private` est réservé aux tests.
pub async fn render_page(raw: &str, allow_private: bool) -> Result<Value, String> {
    let _slot = try_render_slot().await?;
    let (url, _) = pin_public_target(raw, allow_private).await?;
    let Some(bin) = browser_binary() else {
        return Err(unavailable_message().into());
    };
    let proxy = GuardProxy::start(allow_private).await?;
    let profile = tempfile_dir()?;
    let html = dump_dom(&bin, &url, &proxy, &profile, running_as_root()).await;
    let html = match html {
        Ok(html) => html,
        Err(_) if !running_as_root() => {
            dump_dom(&bin, &url, &proxy, &profile, true).await?
        }
        Err(e) => return Err(e),
    };
    let _ = std::fs::remove_dir_all(&profile);
    drop(proxy);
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

async fn dump_dom(
    bin: &std::path::Path,
    url: &url::Url,
    proxy: &GuardProxy,
    profile: &std::path::Path,
    no_sandbox: bool,
) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new(bin);
    cmd.arg("--headless=new")
        .arg("--disable-gpu")
        .arg("--disable-dev-shm-usage")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-extensions")
        .arg("--disable-background-networking")
        .arg("--disable-sync")
        .arg("--disable-default-apps")
        .arg("--disable-component-update")
        .arg("--mute-audio")
        .arg("--incognito")
        .arg("--disk-cache-size=1")
        .arg("--media-cache-size=1")
        .arg("--js-flags=--max-old-space-size=256")
        .arg("--force-webrtc-ip-handling-policy=disable_non_proxied_udp")
        .arg("--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1")
        .arg(format!("--proxy-server=http://{}", proxy.addr))
        .arg("--proxy-bypass-list=<-loopback>")
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("--virtual-time-budget=8000")
        .arg("--dump-dom")
        .arg(url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if no_sandbox {
        // Root (image Docker) ou bac à sable indisponible : Chrome refuse sinon de démarrer.
        cmd.arg("--no-sandbox");
    }
    let mut child = cmd.spawn().map_err(|e| format!("Navigateur : {e}"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Sortie du navigateur indisponible.".to_string())?;
    let mut stderr = child.stderr.take();
    let mut raw_html = Vec::new();
    let read = async {
        let mut tmp = [0u8; 8192];
        loop {
            let n = stdout.read(&mut tmp).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            if raw_html.len() + n > MAX_PROXY_BODY {
                break;
            }
            raw_html.extend_from_slice(&tmp[..n]);
            if raw_html.windows(7).any(|w| w.eq_ignore_ascii_case(b"</html>")) {
                break;
            }
        }
        Ok::<(), String>(())
    };
    let read_result = tokio::time::timeout(RENDER_TIMEOUT, read).await;
    let _ = child.kill().await;
    read_result.map_err(|_| "Délai du navigateur dépassé.".to_string())??;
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
    async fn start(allow_private: bool) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| e.to_string())?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let (stop, mut rx) = tokio::sync::oneshot::channel();
        let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut rx => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { break };
                        let n = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        if n >= MAX_PROXY_CONNECTIONS {
                            continue;
                        }
                        tokio::spawn(async move {
                            let _ = handle_client(stream, allow_private).await;
                        });
                    }
                }
            }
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

async fn handle_client(mut client: TcpStream, allow_private: bool) -> Result<(), String> {
    let mut buf = vec![0u8; MAX_HEADER];
    let mut filled = 0usize;
    loop {
        if filled == buf.len() {
            return Err("En-tête trop long.".into());
        }
        let n = client.read(&mut buf[filled..]).await.map_err(|e| e.to_string())?;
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
    if method.eq_ignore_ascii_case("CONNECT") {
        return tunnel_connect(client, target, allow_private).await;
    }
    let url = if target.starts_with("http://") || target.starts_with("https://") {
        target.to_string()
    } else {
        let host = head
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("host:"))
            .and_then(|l| l.split_once(':').map(|(_, v)| v.trim()))
            .unwrap_or("");
        format!("http://{host}{target}")
    };
    forward_http(client, method, &url, &head, &buf[header_end..filled], allow_private).await
}

async fn tunnel_connect(
    mut client: TcpStream,
    target: &str,
    allow_private: bool,
) -> Result<(), String> {
    let (host, port) = split_host_port(target)?;
    let url = format!("https://{host}:{port}/");
    // pin_public_target exige http(s) ; le port est celui du CONNECT.
    let pinned = pin_connect(&host, port, allow_private).await?;
    let mut upstream = TcpStream::connect(pinned)
        .await
        .map_err(|_| "Connexion refusée.".to_string())?;
    let _ = url;
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await
        .map_err(|e| e.to_string())?;
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

async fn pin_connect(host: &str, port: u16, allow_private: bool) -> Result<SocketAddr, String> {
    let probe = format!("https://{host}/");
    let (_, addrs) = pin_public_target(&probe, allow_private).await?;
    let mut addr = *addrs.first().ok_or_else(|| "Hôte introuvable.".to_string())?;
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
    let (parsed, addrs) = pin_public_target(url, allow_private).await?;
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
    let proxy = GuardProxy::start(allow_private).await?;
    let addr = proxy.addr;
    std::mem::forget(proxy);
    Ok(addr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn proxy_refuses_loopback_connect() {
        let addr = proxy_for_test(false).await.unwrap();
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"CONNECT 127.0.0.1:9 HTTP/1.1\r\nHost: 127.0.0.1:9\r\n\r\n")
            .await
            .unwrap();
        let mut buf = vec![0u8; 256];
        let n = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut buf))
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or(0);
        let text = String::from_utf8_lossy(&buf[..n]);
        assert!(
            !text.contains("200"),
            "le proxy ne doit pas ouvrir un tunnel local : {text}"
        );
    }

    #[test]
    fn missing_browser_has_a_clear_message() {
        assert!(unavailable_message().contains("sans exécuter JavaScript"));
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
    async fn renders_javascript_on_a_local_page() {
        if browser_binary().is_none() {
            return;
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { break };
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
        let rendered = render_page(&url, true).await.expect("rendu local");
        let text = rendered["text"].as_str().unwrap_or("");
        assert!(text.contains("RENDU_JS_OK"), "{rendered}");
    }
}
