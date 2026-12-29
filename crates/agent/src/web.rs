//! Accès web public pour les agents : recherche, lecture de pages, téléchargement d'assets.
//!
//! Uniquement HTTP(S) public. Les adresses privées, loopback, link-local et les
//! endpoints de métadonnées cloud sont refusés, y compris après résolution DNS
//! et à chaque redirection. Aucun cookie ni identifiant n'est envoyé.

use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use url::Url;

pub const MAX_HITS: usize = 5;
pub const MAX_TEXT_CHARS: usize = 16_000;
pub const MAX_HTML_CHARS: usize = 40_000;
pub const MAX_PAGE_BYTES: usize = 2_000_000;
pub const MAX_ASSET_BYTES: usize = 4_000_000;
pub const MAX_ASSETS_LISTED: usize = 40;
pub const MAX_ASSETS_SAVED: usize = 24;
pub const MAX_REDIRECTS: usize = 5;
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(12);

const USER_AGENT: &str = "DevForgeAgent/2.0 (lecture de pages publiques)";

const JS_NOTE: &str = "Le HTML initial, le texte extrait et les fichiers liés (CSS, JS, images) sont disponibles. Le DOM après exécution JavaScript n'est pas rendu : pas de navigateur headless.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchKind {
    Page,
    Asset,
}

#[derive(Debug, Clone)]
pub struct Fetched {
    pub url: String,
    pub final_url: String,
    pub status: u16,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetRef {
    pub url: String,
    pub kind: String,
}

#[derive(Debug, Clone, Copy)]
pub struct FetchPolicy {
    /// Réservé aux tests locaux. En production, toujours faux.
    pub allow_private: bool,
    pub max_bytes: usize,
    pub timeout: Duration,
}

impl FetchPolicy {
    pub fn public_page() -> Self {
        Self {
            allow_private: false,
            max_bytes: MAX_PAGE_BYTES,
            timeout: FETCH_TIMEOUT,
        }
    }

    pub fn public_asset() -> Self {
        Self {
            allow_private: false,
            max_bytes: MAX_ASSET_BYTES,
            timeout: FETCH_TIMEOUT,
        }
    }

    #[cfg(test)]
    pub fn test_local(max_bytes: usize) -> Self {
        Self {
            allow_private: true,
            max_bytes,
            timeout: Duration::from_secs(3),
        }
    }
}

pub async fn web_search(query: &str) -> Value {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > 300 {
        return json!({"ok": false, "error": "Indique une recherche courte."});
    }
    match fetch_search(query).await {
        Ok(hits) if hits.is_empty() => json!({"ok": true, "query": query, "results": []}),
        Ok(hits) => json!({
            "ok": true,
            "query": query,
            "results": hits.into_iter().take(MAX_HITS).map(|h| json!({
                "title": h.title,
                "url": h.url,
                "snippet": h.snippet,
            })).collect::<Vec<_>>(),
        }),
        Err(e) => json!({"ok": false, "error": e}),
    }
}

pub async fn web_fetch(raw: &str, include_html: bool, include_assets: bool) -> Value {
    web_fetch_with(
        raw,
        include_html,
        include_assets,
        FetchPolicy::public_page(),
    )
    .await
}

/// Comme `web_fetch`, puis rendu JavaScript si demandé ou si la page est une application JS.
pub async fn web_fetch_rendered(
    raw: &str,
    include_html: bool,
    include_assets: bool,
    render: Option<bool>,
) -> Value {
    let mut base = web_fetch(raw, include_html, include_assets).await;
    if base.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return base;
    }
    let spa = base.get("spa").and_then(|v| v.as_bool()).unwrap_or(false);
    let want = render.unwrap_or(spa);
    if !want {
        return base;
    }
    match crate::browser::render_page(raw, false).await {
        Ok(rendered) => {
            base["rendered"] = json!(true);
            if let Some(text) = rendered.get("text") {
                base["text"] = text.clone();
            }
            if rendered.get("title").and_then(|v| v.as_str()).is_some() {
                base["title"] = rendered["title"].clone();
            }
            base["javascript"] = rendered["javascript"].clone();
            base["text_truncated"] = rendered["text_truncated"].clone();
            base
        }
        Err(e) => {
            base["rendered"] = json!(false);
            base["javascript"] = json!(e);
            base
        }
    }
}

pub async fn web_fetch_with(
    raw: &str,
    include_html: bool,
    include_assets: bool,
    policy: FetchPolicy,
) -> Value {
    match fetch_public(raw, policy).await {
        Ok(page) => page_to_json(&page, include_html, include_assets),
        Err(e) => json!({"ok": false, "error": e}),
    }
}

pub async fn fetch_public(raw: &str, policy: FetchPolicy) -> Result<Fetched, String> {
    let start = normalize_fetch_url(raw, policy.allow_private)?;
    let mut current = start.clone();
    for hop in 0..=MAX_REDIRECTS {
        let resolved = resolve_destination(&current, policy.allow_private).await?;
        let client = pinned_client(&current, &resolved, policy.timeout)?;
        let res = client
            .get(current.as_str())
            .header("Accept", "*/*")
            .header("Accept-Encoding", "identity")
            .header("User-Agent", USER_AGENT)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if let Some(addr) = res.remote_addr() {
            if metadata_or_link_local_ip(addr.ip())
                || (!policy.allow_private && !ip_is_public(addr.ip()))
            {
                return Err("Adresse de destination refusée.".into());
            }
        }
        let status = res.status();
        if status.is_redirection() {
            if hop == MAX_REDIRECTS {
                return Err("Trop de redirections.".into());
            }
            let loc = res
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| "Redirection sans adresse.".to_string())?;
            current = current
                .join(loc)
                .map_err(|_| "Redirection invalide.".to_string())?;
            current = normalize_parsed(current, policy.allow_private)?;
            continue;
        }
        if !status.is_success() {
            return Err(format!("Réponse {}.", status.as_u16()));
        }
        if let Some(len) = res.content_length() {
            if len as usize > policy.max_bytes {
                return Err("Fichier trop lourd.".into());
            }
        }
        let content_type = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let final_url = current.to_string();
        let bytes = read_limited(res, policy.max_bytes).await?;
        return Ok(Fetched {
            url: start.to_string(),
            final_url,
            status: status.as_u16(),
            content_type,
            bytes,
        });
    }
    Err("Trop de redirections.".into())
}

async fn fetch_search(query: &str) -> Result<Vec<SearchHit>, String> {
    if let Ok(base) = std::env::var("DEVFORGE_SEARXNG_URL") {
        let base = base.trim().trim_end_matches('/').to_string();
        if !base.is_empty() {
            let url = format!("{base}/search?format=json&q={}", urlencoding::encode(query));
            let body = search_get(&url, None).await?;
            return Ok(parse_searxng(&body));
        }
    }
    if let Ok(key) = std::env::var("DEVFORGE_BRAVE_API_KEY") {
        let key = key.trim().to_string();
        if !key.is_empty() {
            let url = format!(
                "https://api.search.brave.com/res/v1/web/search?count=5&q={}",
                urlencoding::encode(query)
            );
            let body = search_get(&url, Some(&key)).await?;
            return Ok(parse_brave(&body));
        }
    }
    let url = format!(
        "https://html.duckduckgo.com/html/?q={}",
        urlencoding::encode(query)
    );
    let body = search_get(&url, None).await?;
    Ok(parse_duckduckgo_html(&body))
}

async fn search_get(url: &str, brave_key: Option<&str>) -> Result<String, String> {
    let policy = FetchPolicy::public_page();
    let parsed = normalize_fetch_url(url, false)?;
    let resolved = resolve_destination(&parsed, false).await?;
    let client = pinned_client(&parsed, &resolved, policy.timeout)?;
    let mut req = client
        .get(parsed.as_str())
        .header("Accept-Encoding", "identity")
        .header("User-Agent", USER_AGENT);
    if let Some(key) = brave_key {
        req = req.header("X-Subscription-Token", key);
    }
    let res = req.send().await.map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("Réponse {}.", res.status().as_u16()));
    }
    let bytes = read_limited(res, policy.max_bytes).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn pinned_client(
    url: &Url,
    addrs: &[SocketAddr],
    timeout: Duration,
) -> Result<reqwest::Client, String> {
    let host = url.host_str().ok_or_else(|| "Hôte manquant.".to_string())?;
    reqwest::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(host, addrs)
        .no_proxy()
        .build()
        .map_err(|e| e.to_string())
}

async fn read_limited(mut res: reqwest::Response, max: usize) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    loop {
        let chunk = res.chunk().await.map_err(|e| e.to_string())?;
        let Some(chunk) = chunk else { break };
        if buf.len() + chunk.len() > max {
            return Err("Fichier trop lourd.".into());
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

pub fn page_to_json(page: &Fetched, include_html: bool, include_assets: bool) -> Value {
    let mime = mime_of(&page.content_type);
    let textual = is_textual(&mime, &page.bytes);
    if !textual {
        return json!({
            "ok": true,
            "url": page.url,
            "final_url": page.final_url,
            "status": page.status,
            "content_type": page.content_type,
            "bytes": page.bytes.len(),
            "binary": true,
            "javascript": JS_NOTE,
            "hint": "Fichier binaire (image, police, archive…). Pour le conserver, utilise web_save dans le projet."
        });
    }
    let body = String::from_utf8_lossy(&page.bytes).into_owned();
    let looks_html = mime.contains("html") || looks_like_html(&body);
    if !looks_html {
        let (text, truncated) = clip_chars(&body, MAX_TEXT_CHARS);
        return json!({
            "ok": true,
            "url": page.url,
            "final_url": page.final_url,
            "status": page.status,
            "content_type": page.content_type,
            "bytes": page.bytes.len(),
            "text": text,
            "truncated": truncated,
            "javascript": JS_NOTE
        });
    }
    let text_full = html_to_text(&body);
    let (text, text_truncated) = clip_chars(&text_full, MAX_TEXT_CHARS);
    let title = extract_title(&body);
    let assets = if include_assets {
        extract_assets(&body, &page.final_url)
    } else {
        Vec::new()
    };
    let spa = looks_like_spa(&body, &text_full);
    let mut out = json!({
        "ok": true,
        "url": page.url,
        "final_url": page.final_url,
        "status": page.status,
        "content_type": page.content_type,
        "bytes": page.bytes.len(),
        "title": title,
        "text": text,
        "text_truncated": text_truncated,
        "spa": spa,
        "javascript": JS_NOTE,
        "assets": assets.iter().map(|a| json!({"url": a.url, "kind": a.kind})).collect::<Vec<_>>(),
    });
    if include_html {
        let (html, html_truncated) = clip_chars(&body, MAX_HTML_CHARS);
        out["html"] = json!(html);
        out["html_truncated"] = json!(html_truncated);
        if html_truncated {
            out["hint"] = json!("HTML tronqué dans la réponse. Enregistre la page avec web_save puis lis le fichier pour le source complet.");
        }
    }
    if spa {
        out["hint"] = json!("Cette page semble être une application JavaScript. Le HTML initial peut être presque vide ; le contenu affiché après exécution du script n'est pas visible.");
    }
    out
}

pub fn normalize_fetch_url(raw: &str, allow_private: bool) -> Result<Url, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("Adresse publique http(s) requise.".into());
    }
    let parsed = Url::parse(raw).map_err(|_| "Adresse publique http(s) requise.".to_string())?;
    normalize_parsed(parsed, allow_private)
}

fn normalize_parsed(parsed: Url, allow_private: bool) -> Result<Url, String> {
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err("Adresse publique http(s) requise.".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Les identifiants dans l'adresse sont refusés.".into());
    }
    if parsed.as_str().chars().any(|c| c.is_control()) {
        return Err("Adresse publique http(s) requise.".into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "Hôte manquant.".to_string())?;
    if blocked_hostname(&host.trim().trim_matches('.').to_ascii_lowercase())
        || metadata_host(host)
        || link_local_literal(host)
    {
        return Err("Adresse privée, locale ou de métadonnées refusée.".into());
    }
    if !allow_private && !host_looks_public(host) {
        return Err("Adresse publique http(s) requise.".into());
    }
    Ok(parsed)
}

/// Contrôle syntaxique historique : hôte public, sans résolution DNS.
pub fn public_http_url(raw: &str) -> Option<String> {
    normalize_fetch_url(raw, false).ok().map(|u| u.to_string())
}

/// Résout l'hôte et refuse toute adresse privée, locale ou de métadonnées.
pub async fn pin_public_target(
    raw: &str,
    allow_private: bool,
) -> Result<(Url, Vec<SocketAddr>), String> {
    let url = normalize_fetch_url(raw, allow_private)?;
    let addrs = resolve_destination(&url, allow_private).await?;
    Ok((url, addrs))
}

async fn resolve_destination(url: &Url, allow_private: bool) -> Result<Vec<SocketAddr>, String> {
    let host = url.host_str().ok_or_else(|| "Hôte manquant.".to_string())?;
    let port = url.port_or_known_default().unwrap_or(80);
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| "Hôte introuvable.".to_string())?
        .collect();
    if addrs.is_empty() {
        return Err("Hôte introuvable.".into());
    }
    for addr in &addrs {
        if metadata_or_link_local_ip(addr.ip()) {
            return Err("Adresse privée, locale ou de métadonnées refusée.".into());
        }
        if !allow_private && !ip_is_public(addr.ip()) {
            return Err("Adresse privée, locale ou de métadonnées refusée.".into());
        }
    }
    Ok(addrs)
}

fn host_looks_public(host: &str) -> bool {
    let host = host.trim().trim_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    if blocked_hostname(&host) {
        return false;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return ip_is_public(ip);
    }
    if looks_like_odd_ipv4(&host) {
        return false;
    }
    host.contains('.')
}

fn blocked_hostname(host: &str) -> bool {
    host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.ends_with(".lan")
        || metadata_host(host)
}

fn metadata_host(host: &str) -> bool {
    let host = host.trim().trim_matches('.').to_ascii_lowercase();
    host == "metadata.google.internal"
        || host == "metadata.goog"
        || host == "metadata"
        || host == "instance-data"
        || host.ends_with(".metadata.google.internal")
}

fn link_local_literal(host: &str) -> bool {
    host.parse::<IpAddr>()
        .map(metadata_or_link_local_ip)
        .unwrap_or(false)
}

fn metadata_or_link_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local() || v4.octets()[0] == 169 && v4.octets()[1] == 254,
        IpAddr::V6(v6) => {
            let segs = v6.segments();
            (segs[0] & 0xffc0) == 0xfe80
        }
    }
}

fn looks_like_odd_ipv4(host: &str) -> bool {
    if host.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    if host.starts_with("0x") || host.contains(".0x") {
        return true;
    }
    false
}

pub fn ip_is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => ipv4_is_public(v4),
        IpAddr::V6(v6) => ipv6_is_public(v6),
    }
}

fn ipv4_is_public(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    if ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
    {
        return false;
    }
    if a == 192 && b == 0 && ip.octets()[2] == 2 {
        return false;
    }
    if a == 198 && b == 51 && ip.octets()[2] == 100 {
        return false;
    }
    if a == 203 && b == 0 && ip.octets()[2] == 113 {
        return false;
    }
    if a == 100 && (64..=127).contains(&b) {
        return false;
    }
    if a == 169 && b == 254 {
        return false;
    }
    if a == 192 && b == 0 && ip.octets()[2] == 0 {
        return false;
    }
    if a >= 240 {
        return false;
    }
    true
}

fn ipv6_is_public(ip: Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    let segs = ip.segments();
    if (segs[0] & 0xfe00) == 0xfc00 {
        return false;
    }
    if (segs[0] & 0xffc0) == 0xfe80 {
        return false;
    }
    if let Some(v4) = ip.to_ipv4_mapped() {
        return ipv4_is_public(v4);
    }
    // NAT64 64:ff9b::/96 et 6to4 2002::/16 encapsulent une IPv4. Une IPv4 privée
    // ainsi déguisée ne doit pas devenir une destination publique.
    if segs[0] == 0x0064
        && segs[1] == 0xff9b
        && segs[2] == 0
        && segs[3] == 0
        && segs[4] == 0
        && segs[5] == 0
    {
        return ipv4_is_public(embedded_ipv4(segs[6], segs[7]));
    }
    if segs[0] == 0x2002 {
        return ipv4_is_public(embedded_ipv4(segs[1], segs[2]));
    }
    true
}

fn embedded_ipv4(hi: u16, lo: u16) -> Ipv4Addr {
    Ipv4Addr::new(
        (hi >> 8) as u8,
        (hi & 0xff) as u8,
        (lo >> 8) as u8,
        (lo & 0xff) as u8,
    )
}

pub fn html_to_text(html: &str) -> String {
    let without_blocks = strip_block(html, "script");
    let without_blocks = strip_block(&without_blocks, "style");
    let without_blocks = strip_block(&without_blocks, "noscript");
    let text = strip_tags(&decode_entities(&without_blocks));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_block(html: &str, tag: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let lower_tag = tag.to_ascii_lowercase();
    let mut rest = html;
    loop {
        let lower = rest.to_ascii_lowercase();
        let open = format!("<{lower_tag}");
        let Some(at) = lower.find(&open) else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..at]);
        let after = &rest[at..];
        let lower_after = after.to_ascii_lowercase();
        let close = format!("</{lower_tag}>");
        if let Some(end) = lower_after.find(&close) {
            rest = &after[end + close.len()..];
        } else {
            break;
        }
    }
    out
}

fn strip_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for c in raw.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn decode_entities(raw: &str) -> String {
    raw.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

pub fn extract_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let open_end = lower[start..].find('>')? + start + 1;
    let close = lower[open_end..].find("</title>")? + open_end;
    let t = html
        .get(open_end..close)?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if t.is_empty() {
        None
    } else {
        Some(t.chars().take(160).collect())
    }
}

pub fn extract_assets(html: &str, base: &str) -> Vec<AssetRef> {
    let Ok(base) = Url::parse(base) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (attr, kind_hint) in [("href", ""), ("src", ""), ("srcset", "image")] {
        for raw in attr_values(html, attr) {
            let candidates: Vec<&str> = if attr == "srcset" {
                raw.split(',')
                    .map(|p| p.split_whitespace().next().unwrap_or(""))
                    .collect()
            } else {
                vec![raw.as_str()]
            };
            for cand in candidates {
                let Some(abs) = absolutize(&base, cand) else {
                    continue;
                };
                if Url::parse(&abs)
                    .ok()
                    .filter(|u| u.scheme() == "http" || u.scheme() == "https")
                    .filter(|u| u.username().is_empty() && u.password().is_none())
                    .is_none()
                {
                    continue;
                }
                if !seen.insert(abs.clone()) {
                    continue;
                }
                let kind = if !kind_hint.is_empty() {
                    kind_hint.to_string()
                } else {
                    asset_kind(&abs, attr, html)
                };
                if kind == "skip" {
                    continue;
                }
                out.push(AssetRef { url: abs, kind });
                if out.len() >= MAX_ASSETS_LISTED {
                    return out;
                }
            }
        }
    }
    out
}

fn attr_values(html: &str, attr: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = html.to_ascii_lowercase();
    let key = format!("{attr}=");
    let mut from = 0;
    while let Some(rel) = lower[from..].find(&key) {
        let at = from + rel + key.len();
        let rest = &html[at..];
        let value = if let Some(stripped) = rest.strip_prefix('"') {
            stripped.split('"').next().unwrap_or("")
        } else if let Some(stripped) = rest.strip_prefix('\'') {
            stripped.split('\'').next().unwrap_or("")
        } else {
            rest.split(|c: char| c.is_whitespace() || c == '>')
                .next()
                .unwrap_or("")
        };
        if !value.is_empty() {
            out.push(value.to_string());
        }
        from = at + 1;
        if from >= html.len() {
            break;
        }
    }
    out
}

fn absolutize(base: &Url, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty()
        || raw.starts_with("data:")
        || raw.starts_with("javascript:")
        || raw.starts_with('#')
    {
        return None;
    }
    base.join(raw).ok().map(|u| u.to_string())
}

fn asset_kind(url: &str, attr: &str, html: &str) -> String {
    let lower = url.to_ascii_lowercase();
    let path = lower.split(['?', '#']).next().unwrap_or(&lower);
    if path.ends_with(".css") {
        return "css".into();
    }
    if path.ends_with(".js") || path.ends_with(".mjs") || path.ends_with(".cjs") {
        return "js".into();
    }
    if [
        ".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".ico", ".avif",
    ]
    .iter()
    .any(|e| path.ends_with(e))
    {
        return "image".into();
    }
    if attr == "src" {
        if html.to_ascii_lowercase().contains("<script")
            && (path.ends_with(".js") || !path.contains('.'))
        {
            return "js".into();
        }
        return "other".into();
    }
    if attr == "href" {
        return "skip".into();
    }
    "other".into()
}

fn looks_like_html(body: &str) -> bool {
    let t = body.trim_start().to_ascii_lowercase();
    t.starts_with("<!doctype html") || t.starts_with("<html") || t.contains("<html")
}

fn looks_like_spa(html: &str, text: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    let scripts = lower.matches("<script").count();
    let short = text.chars().count() < 400;
    let root = lower.contains("id=\"root\"")
        || lower.contains("id=\"app\"")
        || lower.contains("id=\"__next\"")
        || lower.contains("id=\"__nuxt\"");
    scripts >= 1 && short && (root || scripts >= 3)
}

fn mime_of(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn is_textual(mime: &str, bytes: &[u8]) -> bool {
    if mime.starts_with("text/")
        || mime.contains("json")
        || mime.contains("javascript")
        || mime.contains("xml")
        || mime.contains("svg")
    {
        return true;
    }
    if mime.starts_with("image/") || mime.starts_with("audio/") || mime.starts_with("video/") {
        return false;
    }
    std::str::from_utf8(bytes).is_ok() && !bytes.iter().any(|b| *b == 0)
}

pub fn guess_extension(url: &str, content_type: &str, kind: FetchKind) -> &'static str {
    let mime = mime_of(content_type);
    if mime.contains("html") {
        return "html";
    }
    if mime.contains("css") {
        return "css";
    }
    if mime.contains("javascript") {
        return "js";
    }
    if mime.contains("svg") {
        return "svg";
    }
    if mime.contains("png") {
        return "png";
    }
    if mime.contains("jpeg") {
        return "jpg";
    }
    if mime.contains("webp") {
        return "webp";
    }
    if mime.contains("gif") {
        return "gif";
    }
    if mime.contains("json") {
        return "json";
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    if let Some(ext) = path.rsplit('.').next() {
        let ext = ext.to_ascii_lowercase();
        if ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric()) && path.contains('.') {
            return match ext.as_str() {
                "css" => "css",
                "js" | "mjs" => "js",
                "png" => "png",
                "jpg" | "jpeg" => "jpg",
                "gif" => "gif",
                "webp" => "webp",
                "svg" => "svg",
                "ico" => "ico",
                "json" => "json",
                "html" | "htm" => "html",
                _ => {
                    if kind == FetchKind::Page {
                        "html"
                    } else {
                        "bin"
                    }
                }
            };
        }
    }
    if kind == FetchKind::Page {
        "html"
    } else {
        "bin"
    }
}

pub fn safe_rel_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return Err("Chemin invalide : pas de '..' ni chemins absolus.".into());
    }
    let raw = trimmed.trim_start_matches('/');
    if raw.is_empty() {
        return Err("Chemin vide.".into());
    }
    if raw.contains("..") || raw.contains('\\') {
        return Err("Chemin invalide : pas de '..' ni chemins absolus.".into());
    }
    if raw.chars().any(|c| c.is_control()) {
        return Err("Chemin invalide.".into());
    }
    Ok(raw.to_string())
}

pub fn default_capture_path(url: &str, filename: &str) -> String {
    let host = Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| sanitize_segment(h)))
        .unwrap_or_else(|| "page".into());
    format!("web-capture/{host}/{filename}")
}

pub fn filename_from_url(url: &str, fallback: &str) -> String {
    let path = Url::parse(url)
        .ok()
        .map(|u| u.path().trim_end_matches('/').to_string())
        .unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or("");
    let name = sanitize_segment(name);
    if name.is_empty() || name == "." {
        fallback.to_string()
    } else {
        name
    }
}

fn sanitize_segment(raw: &str) -> String {
    let s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    s.trim_matches('-').chars().take(80).collect()
}

fn clip_chars(text: &str, max: usize) -> (String, bool) {
    if text.chars().count() <= max {
        (text.to_string(), false)
    } else {
        (text.chars().take(max).collect::<String>() + "…", true)
    }
}

fn clip(text: &str, max: usize) -> String {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= max {
        t
    } else {
        let clipped: String = t.chars().take(max).collect();
        format!("{clipped}…")
    }
}

pub fn parse_duckduckgo_html(html: &str) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let mut rest = html;
    while hits.len() < MAX_HITS {
        let Some(start) = rest.find("result__a") else {
            break;
        };
        rest = &rest[start + "result__a".len()..];
        let Some(href_at) = rest.find("href=\"") else {
            break;
        };
        let href_from = &rest[href_at + 6..];
        let Some(href_end) = href_from.find('"') else {
            break;
        };
        let href = &href_from[..href_end];
        let after_href = &href_from[href_end + 1..];
        let Some(gt) = after_href.find('>') else {
            break;
        };
        let after_gt = &after_href[gt + 1..];
        let Some(end) = after_gt.find("</a>") else {
            break;
        };
        let title = strip_tags(&decode_entities(&after_gt[..end]));
        let url = unwrap_ddg_href(href);
        rest = &after_gt[end + 4..];
        if title.is_empty() || public_http_url(&url).is_none() {
            continue;
        }
        let snippet = next_snippet(rest);
        hits.push(SearchHit {
            title: clip(&title, 140),
            url,
            snippet: clip(&snippet, 240),
        });
    }
    hits
}

fn next_snippet(html: &str) -> String {
    let Some(at) = html.find("result__snippet") else {
        return String::new();
    };
    let after = &html[at..];
    let Some(gt) = after.find('>') else {
        return String::new();
    };
    let body = &after[gt + 1..];
    let end = body.find("</").unwrap_or(body.len().min(400));
    strip_tags(&decode_entities(&body[..end]))
}

pub fn parse_searxng(body: &str) -> Vec<SearchHit> {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let Some(arr) = v.get("results").and_then(|r| r.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let url = item.get("url").and_then(|u| u.as_str()).unwrap_or("");
            let title = item
                .get("title")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .trim();
            if title.is_empty() || public_http_url(url).is_none() {
                return None;
            }
            let snippet = item.get("content").and_then(|c| c.as_str()).unwrap_or("");
            Some(SearchHit {
                title: clip(title, 140),
                url: url.to_string(),
                snippet: clip(&strip_tags(snippet), 240),
            })
        })
        .take(MAX_HITS)
        .collect()
}

pub fn parse_brave(body: &str) -> Vec<SearchHit> {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let Some(arr) = v.pointer("/web/results").and_then(|r| r.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let url = item.get("url").and_then(|u| u.as_str()).unwrap_or("");
            let title = item
                .get("title")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .trim();
            if title.is_empty() || public_http_url(url).is_none() {
                return None;
            }
            let snippet = item
                .get("description")
                .and_then(|c| c.as_str())
                .unwrap_or("");
            Some(SearchHit {
                title: clip(title, 140),
                url: url.to_string(),
                snippet: clip(snippet, 240),
            })
        })
        .take(MAX_HITS)
        .collect()
}

fn unwrap_ddg_href(href: &str) -> String {
    let href = href.trim();
    if let Some(q) = href.split("uddg=").nth(1) {
        let enc = q.split('&').next().unwrap_or(q);
        return urlencoding::decode(enc)
            .map(|s| s.into_owned())
            .unwrap_or_else(|_| enc.to_string());
    }
    if let Some(rest) = href.strip_prefix("//") {
        return format!("https://{rest}");
    }
    href.to_string()
}

pub fn asset_save_name(url: &str, index: usize, content_type: &str) -> String {
    let fallback = format!(
        "asset-{index}.{}",
        guess_extension(url, content_type, FetchKind::Asset)
    );
    let name = filename_from_url(url, &fallback);
    if name.contains('.') {
        name
    } else {
        format!(
            "{name}.{}",
            guess_extension(url, content_type, FetchKind::Asset)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn duckduckgo_html_yields_public_hits() {
        let html = r#"
            <a class="result__a" href="https://duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.example.com%2Ffsd&rut=1">Conduite autonome</a>
            <a class="result__snippet" href="x">Disponible en France.</a>
            <a class="result__a" href="http://127.0.0.1/secret">Interne</a>
        "#;
        let hits = parse_duckduckgo_html(html);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://www.example.com/fsd");
        assert_eq!(hits[0].title, "Conduite autonome");
        assert!(hits[0].snippet.contains("France"));
    }

    #[test]
    fn searxng_and_brave_json_keep_public_results() {
        let sx = r#"{"results":[{"title":"Tesla","url":"https://example.com/t","content":"FSD"},{"title":"x","url":"http://localhost/a","content":"no"}]}"#;
        let hits = parse_searxng(sx);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].snippet, "FSD");
        let brave = r#"{"web":{"results":[{"title":"Page","url":"https://example.com/p","description":"Texte"}]}}"#;
        assert_eq!(parse_brave(brave)[0].title, "Page");
    }

    #[test]
    fn page_text_drops_scripts_and_private_urls_are_refused() {
        let text = html_to_text(
            "<style>body{}</style><script>alert(1)</script><p>Bonjour&nbsp;<b>TAD</b></p>",
        );
        assert_eq!(text, "Bonjour TAD");
        assert!(public_http_url("https://example.com/a").is_some());
        assert!(public_http_url("http://127.0.0.1/x").is_none());
        assert!(public_http_url("http://192.168.1.2/x").is_none());
        assert!(public_http_url("http://10.0.0.5/").is_none());
        assert!(!ip_is_public("64:ff9b::192.168.1.1".parse().unwrap()));
        assert!(!ip_is_public("64:ff9b::7f00:1".parse().unwrap()));
        assert!(!ip_is_public("2002:c0a8:0101::1".parse().unwrap()));
        assert!(!ip_is_public("2002:0a00:0001::".parse().unwrap()));
        assert!(ip_is_public("2002:0808:0808::1".parse().unwrap()));
        assert!(ip_is_public("64:ff9b::808:808".parse().unwrap()));
        assert!(public_http_url("http://169.254.169.254/").is_none());
        assert!(public_http_url("http://[::1]/").is_none());
        assert!(public_http_url("file:///etc/passwd").is_none());
        assert!(public_http_url("https://localhost/a").is_none());
        assert!(public_http_url("https://user:pass@example.com/a").is_none());
        assert!(public_http_url("http://2130706433/").is_none());
        assert!(public_http_url("https://metadata.google.internal/").is_none());
    }

    #[test]
    fn extracts_linked_css_js_and_images() {
        let html = r#"
            <link rel="stylesheet" href="/static/app.css">
            <script src="https://cdn.example.com/app.js"></script>
            <img src="img/logo.png" srcset="img/logo.png 1x, img/logo@2x.png 2x">
            <a href="/about">À propos</a>
        "#;
        let assets = extract_assets(html, "https://demo.example.com/hovira/devices");
        let urls: Vec<_> = assets.iter().map(|a| a.url.as_str()).collect();
        assert!(
            urls.iter().any(|u| u.contains("/static/app.css")),
            "{urls:?}"
        );
        assert!(
            urls.iter().any(|u| u.contains("cdn.example.com/app.js")),
            "{urls:?}"
        );
        assert!(
            urls.iter().any(|u| u.contains("/hovira/img/logo.png")),
            "{urls:?}"
        );
        assert!(!urls.iter().any(|u| u.ends_with("/about")), "{urls:?}");
    }

    #[test]
    fn detects_javascript_shell() {
        let html = r#"<html><body><div id="root"></div><script src="/app.js"></script><script src="/vendor.js"></script><script src="/runtime.js"></script></body></html>"#;
        let text = html_to_text(html);
        assert!(looks_like_spa(html, &text));
    }

    async fn serve(handler: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req.split_whitespace().nth(1).unwrap_or("/");
                let (status, ctype, body): (&str, &str, Vec<u8>) = match (handler, path) {
                    ("page", _) => (
                        "200 OK",
                        "text/html; charset=utf-8",
                        br#"<html><head><title>Hovira</title><link rel="stylesheet" href="/app.css"><script src="/app.js"></script></head><body><h1>Appareils</h1><img src="/logo.png"></body></html>"#.to_vec(),
                    ),
                    ("redir-private", _) => (
                        "302 Found",
                        "text/plain",
                        b"go".to_vec(),
                    ),
                    ("big", _) => ("200 OK", "text/plain", vec![b'a'; 64]),
                    _ => ("404 Not Found", "text/plain", b"no".to_vec()),
                };
                let extra = if handler == "redir-private" {
                    "Location: http://169.254.169.254/latest/meta-data\r\n"
                } else {
                    ""
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.write_all(&body).await;
            }
        });
        format!("http://{addr}/")
    }

    #[tokio::test]
    async fn fetch_reads_html_text_and_assets() {
        let url = serve("page").await;
        let v = web_fetch_with(&url, true, true, FetchPolicy::test_local(10_000)).await;
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(v["title"], "Hovira");
        assert!(v["html"].as_str().unwrap().contains("Appareils"));
        assert!(v["text"].as_str().unwrap().contains("Appareils"));
        let assets = v["assets"].as_array().unwrap();
        assert!(assets.iter().any(|a| a["kind"] == "css"));
        assert!(assets.iter().any(|a| a["kind"] == "js"));
        assert!(assets.iter().any(|a| a["kind"] == "image"));
        assert!(v["javascript"].as_str().unwrap().contains("JavaScript"));
    }

    #[tokio::test]
    async fn public_fetch_refuses_loopback_and_metadata() {
        let url = serve("page").await;
        let local = web_fetch(&url, true, true).await;
        assert_eq!(local["ok"], false, "{local}");
        let meta = web_fetch("http://169.254.169.254/latest/meta-data", true, false).await;
        assert_eq!(meta["ok"], false);
        let creds = web_fetch("https://user:secret@example.com/", true, false).await;
        assert_eq!(creds["ok"], false);
    }

    #[tokio::test]
    async fn redirect_to_metadata_is_refused() {
        let url = serve("redir-private").await;
        let v = web_fetch_with(&url, true, false, FetchPolicy::test_local(10_000)).await;
        // Le premier saut local est autorisé en test, la redirection vers les métadonnées non.
        // normalize_parsed avec allow_private=true laisse passer 169.254 au premier contrôle d'hôte,
        // donc on refuse explicitement les métadonnées même en politique de test via resolve.
        assert_eq!(v["ok"], false, "{v}");
    }

    #[tokio::test]
    async fn oversized_body_is_refused() {
        let url = serve("big").await;
        let v = web_fetch_with(&url, false, false, FetchPolicy::test_local(16)).await;
        assert_eq!(v["ok"], false, "{v}");
        assert!(v["error"].as_str().unwrap().contains("lourd"));
    }

    #[tokio::test]
    async fn localhost_resolves_as_private() {
        let err = fetch_public("http://localhost/", FetchPolicy::public_page())
            .await
            .unwrap_err();
        assert!(
            err.contains("publique") || err.contains("privée") || err.contains("refus"),
            "{err}"
        );
    }
}
