//! Recherche et lecture web pour l'assistant.
//! L'implémentation partagée (SSRF, HTML, assets) vit dans `devforge_agent::web`.

use serde_json::Value;

pub async fn web_search(query: &str) -> Value {
    devforge_agent::web::web_search(query).await
}

pub async fn web_fetch(raw: &str, include_html: bool, include_assets: bool) -> Value {
    devforge_agent::web::web_fetch(raw, include_html, include_assets).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapper_keeps_public_url_guard() {
        assert!(devforge_agent::web::public_http_url("https://example.com/a").is_some());
        assert!(devforge_agent::web::public_http_url("http://127.0.0.1/x").is_none());
        assert!(devforge_agent::web::html_to_text("<p>Bonjour</p>").contains("Bonjour"));
    }

    #[tokio::test]
    async fn fetch_refuses_private_urls() {
        let v = web_fetch("http://127.0.0.1/", true, false).await;
        assert_eq!(v["ok"], false);
    }
}
