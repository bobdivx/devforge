//! Recherche et lecture web pour l'assistant.
//! Aucune clé n'est exigée : DuckDuckGo HTML sert de repli.
//! SearXNG (`DEVFORGE_SEARXNG_URL`) ou Brave (`DEVFORGE_BRAVE_API_KEY`) passent devant s'ils sont configurés.

use serde_json::{json, Value};

const MAX_HITS: usize = 5;
const MAX_PAGE_CHARS: usize = 6_000;
const MAX_BYTES: usize = 800_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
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

pub async fn web_fetch(raw: &str) -> Value {
    let Some(url) = public_http_url(raw) else {
        return json!({"ok": false, "error": "Adresse publique http(s) requise."});
    };
    match fetch_page(&url).await {
        Ok(text) if text.trim().is_empty() => json!({"ok": false, "error": "Page vide."}),
        Ok(text) => json!({"ok": true, "url": url, "text": text}),
        Err(e) => json!({"ok": false, "error": e}),
    }
}

async fn fetch_search(query: &str) -> Result<Vec<SearchHit>, String> {
    if let Ok(base) = std::env::var("DEVFORGE_SEARXNG_URL") {
        let base = base.trim().trim_end_matches('/').to_string();
        if !base.is_empty() {
            let url = format!("{base}/search?format=json&q={}", urlencoding::encode(query));
            let body = http_get(&url, None).await?;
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
            let body = http_get(&url, Some(&key)).await?;
            return Ok(parse_brave(&body));
        }
    }
    let url = format!(
        "https://html.duckduckgo.com/html/?q={}",
        urlencoding::encode(query)
    );
    let body = http_get(&url, None).await?;
    Ok(parse_duckduckgo_html(&body))
}

async fn fetch_page(url: &str) -> Result<String, String> {
    let body = http_get(url, None).await?;
    let text = html_to_text(&body);
    if text.chars().count() > MAX_PAGE_CHARS {
        Ok(text.chars().take(MAX_PAGE_CHARS).collect::<String>() + "…")
    } else {
        Ok(text)
    }
}

async fn http_get(url: &str, brave_key: Option<&str>) -> Result<String, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::limited(4))
        .build()
        .map_err(|e| e.to_string())?
        .get(url)
        .header("Accept-Encoding", "identity")
        .header(
            "User-Agent",
            "DevForgeAssistant/1.0 (recherche personnelle ; +https://devforge.local)",
        );
    if let Some(key) = brave_key {
        builder = builder.header("X-Subscription-Token", key);
    }
    let res = builder.send().await.map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("Réponse {}.", res.status().as_u16()));
    }
    let bytes = res
        .bytes()
        .await
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("Page trop lourde.".into());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn parse_duckduckgo_html(html: &str) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let lower = html;
    let mut rest = lower;
    while hits.len() < MAX_HITS {
        let Some(start) = rest.find("result__a") else { break };
        rest = &rest[start + "result__a".len()..];
        let Some(href_at) = rest.find("href=\"") else { break };
        let href_from = &rest[href_at + 6..];
        let Some(href_end) = href_from.find('"') else { break };
        let href = &href_from[..href_end];
        let after_href = &href_from[href_end + 1..];
        let Some(gt) = after_href.find('>') else { break };
        let after_gt = &after_href[gt + 1..];
        let Some(end) = after_gt.find("</a>") else { break };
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
            let title = item.get("title").and_then(|t| t.as_str()).unwrap_or("").trim();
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
            let title = item.get("title").and_then(|t| t.as_str()).unwrap_or("").trim();
            if title.is_empty() || public_http_url(url).is_none() {
                return None;
            }
            let snippet = item.get("description").and_then(|c| c.as_str()).unwrap_or("");
            Some(SearchHit {
                title: clip(title, 140),
                url: url.to_string(),
                snippet: clip(snippet, 240),
            })
        })
        .take(MAX_HITS)
        .collect()
}

pub fn html_to_text(html: &str) -> String {
    let without_blocks = strip_block(html, "script");
    let without_blocks = strip_block(&without_blocks, "style");
    let without_blocks = strip_block(&without_blocks, "noscript");
    let text = strip_tags(&decode_entities(&without_blocks));
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    flat.trim().to_string()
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

pub fn public_http_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let lower = raw.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return None;
    }
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let rest = raw.split_once("://")?.1;
    let hostport = rest.split(['/', '?', '#']).next().unwrap_or("");
    if hostport.starts_with('[') {
        return None;
    }
    let host = hostport.rsplit_once('@').map(|(_, h)| h).unwrap_or(hostport);
    let host = host.split(':').next().unwrap_or(host).trim().trim_matches('.');
    if host.is_empty() || !host_is_public(host) {
        return None;
    }
    Some(raw.to_string())
}

fn host_is_public(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".local") || host.ends_with(".internal") {
        return false;
    }
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return ipv4_is_public(&host);
    }
    !host.is_empty() && host.contains('.')
}

fn ipv4_is_public(host: &str) -> bool {
    let Ok(ip) = host.parse::<std::net::Ipv4Addr>() else {
        return false;
    };
    let [a, b, _, _] = ip.octets();
    if ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast() {
        return false;
    }
    if a == 100 && (64..=127).contains(&b) {
        return false;
    }
    if a == 169 && b == 254 {
        return false;
    }
    true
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let text = html_to_text("<style>body{}</style><script>alert(1)</script><p>Bonjour&nbsp;<b>TAD</b></p>");
        assert_eq!(text, "Bonjour TAD");
        assert!(text.find("alert").is_none());
        assert!(public_http_url("https://example.com/a").is_some());
        assert!(public_http_url("http://127.0.0.1/x").is_none());
        assert!(public_http_url("http://192.168.1.2/x").is_none());
        assert!(public_http_url("http://10.0.0.5/").is_none());
        assert!(public_http_url("http://169.254.169.254/").is_none());
        assert!(public_http_url("file:///etc/passwd").is_none());
        assert!(public_http_url("https://localhost/a").is_none());
    }
}
