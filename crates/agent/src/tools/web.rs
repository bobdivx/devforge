use async_trait::async_trait;
use devforge_shared::{Result, Tool};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::web::{
    self, default_capture_path, fetch_public, filename_from_url, safe_rel_path, FetchPolicy,
    MAX_ASSETS_SAVED,
};

pub struct WebSearchTool;

#[async_trait]
impl Tool for WebSearchTool {
    fn name(&self) -> &str {
        "web_search"
    }
    fn description(&self) -> &str {
        "Cherche sur le web public. Renvoie jusqu'à 5 résultats (titre, URL, extrait). Enchaîne avec web_fetch pour lire une page."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Recherche courte"}
            },
            "required": ["query"]
        })
    }
    async fn execute(&self, arguments: Value) -> Result<Value> {
        let query = arguments
            .get("query")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        Ok(web::web_search(query).await)
    }
}

pub struct WebFetchTool;

#[async_trait]
impl Tool for WebFetchTool {
    fn name(&self) -> &str {
        "web_fetch"
    }
    fn description(&self) -> &str {
        "Ouvre une page ou un fichier http(s) public. Renvoie le statut, le titre, le texte, le HTML source et la liste des CSS, JS et images liés. \
         Si la page est une application JavaScript, un navigateur isolé rend le DOM quand il est disponible. Adresses privées refusées. Pour enregistrer la page et ses fichiers dans le projet, utilise web_save."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": {"type": "string"},
                "include_html": {"type": "boolean", "description": "Inclure le HTML source (défaut true)"},
                "include_assets": {"type": "boolean", "description": "Lister les CSS, JS et images liés (défaut true)"},
                "render": {"type": "boolean", "description": "Exécuter JavaScript dans un navigateur isolé (défaut : seulement si la page est une application JS)"}
            },
            "required": ["url"]
        })
    }
    async fn execute(&self, arguments: Value) -> Result<Value> {
        let url = arguments.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let include_html = arguments
            .get("include_html")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let include_assets = arguments
            .get("include_assets")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let render = arguments.get("render").and_then(|v| v.as_bool());
        Ok(web::web_fetch_rendered(url, include_html, include_assets, render).await)
    }
}

pub struct WebSaveTool {
    pub pool: Arc<PgPool>,
}

#[async_trait]
impl Tool for WebSaveTool {
    fn name(&self) -> &str {
        "web_save"
    }
    fn description(&self) -> &str {
        "Télécharge une page http(s) publique et, par défaut, ses CSS, JS et images liés, puis les enregistre dans le dossier de travail du projet. \
         Les fichiers binaires (images) sont écrits tels quels. Limites : taille, délai, 24 fichiers liés, adresses publiques uniquement."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "project_uuid": {"type": "string", "description": "UUID du projet (injecté depuis le contexte)"},
                "url": {"type": "string"},
                "path": {"type": "string", "description": "Dossier ou fichier relatif dans le projet. Défaut : web-capture/<hôte>/"},
                "include_assets": {"type": "boolean", "description": "Télécharger aussi CSS, JS et images liés (défaut true)"}
            },
            "required": ["url"]
        })
    }
    async fn execute(&self, arguments: Value) -> Result<Value> {
        let project_uuid = arguments
            .get("project_uuid")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let url = arguments.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let path = arguments
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let include_assets = arguments
            .get("include_assets")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        Ok(save_page(self.pool.as_ref(), project_uuid, url, path, include_assets).await)
    }
}

pub async fn save_page(
    pool: &PgPool,
    project_uuid: &str,
    url: &str,
    path: &str,
    include_assets: bool,
) -> Value {
    save_page_with(
        pool,
        project_uuid,
        url,
        path,
        include_assets,
        FetchPolicy::public_page(),
        FetchPolicy::public_asset(),
    )
    .await
}

pub async fn save_page_with(
    pool: &PgPool,
    project_uuid: &str,
    url: &str,
    path: &str,
    include_assets: bool,
    page_policy: FetchPolicy,
    asset_policy: FetchPolicy,
) -> Value {
    if project_uuid.is_empty() {
        return json!({"ok": false, "error": "project_uuid requis."});
    }
    let workdir = match resolve_workdir(pool, project_uuid).await {
        Ok(w) => w,
        Err(e) => return json!({"ok": false, "error": e}),
    };
    save_into_workdir(
        &workdir,
        url,
        path,
        include_assets,
        page_policy,
        asset_policy,
    )
    .await
}

pub async fn save_into_workdir(
    workdir: &str,
    url: &str,
    path: &str,
    include_assets: bool,
    page_policy: FetchPolicy,
    asset_policy: FetchPolicy,
) -> Value {
    let page = match fetch_public(url, page_policy).await {
        Ok(p) => p,
        Err(e) => return json!({"ok": false, "error": e, "url": url}),
    };
    let dest = if path.is_empty() {
        default_capture_path(&page.final_url, "index.html")
    } else {
        match safe_rel_path(path) {
            Ok(p) => p,
            Err(e) => return json!({"ok": false, "error": e}),
        }
    };
    let page_rel = if dest.ends_with('/') || Path::new(&dest).extension().is_none() {
        format!(
            "{}/{}",
            dest.trim_end_matches('/'),
            filename_from_url(&page.final_url, "index.html")
        )
    } else {
        dest.clone()
    };
    let page_rel = match safe_rel_path(&page_rel) {
        Ok(p) => p,
        Err(e) => return json!({"ok": false, "error": e}),
    };
    if let Err(e) = write_bytes(workdir, &page_rel, &page.bytes) {
        return json!({"ok": false, "error": e});
    }
    let mut saved = vec![json!({
        "path": page_rel,
        "url": page.final_url,
        "bytes": page.bytes.len(),
        "kind": "page",
        "content_type": page.content_type,
    })];
    let mut skipped = Vec::new();
    if include_assets {
        let html = String::from_utf8_lossy(&page.bytes);
        let assets = web::extract_assets(&html, &page.final_url);
        let dir = Path::new(&page_rel)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "web-capture".into());
        for (i, asset) in assets.into_iter().take(MAX_ASSETS_SAVED).enumerate() {
            match fetch_public(&asset.url, asset_policy).await {
                Ok(file) => {
                    let name = web::asset_save_name(&file.final_url, i, &file.content_type);
                    let rel = format!("{dir}/{name}");
                    match safe_rel_path(&rel)
                        .and_then(|p| write_bytes(workdir, &p, &file.bytes).map(|_| p))
                    {
                        Ok(p) => saved.push(json!({
                            "path": p,
                            "url": file.final_url,
                            "bytes": file.bytes.len(),
                            "kind": asset.kind,
                            "content_type": file.content_type,
                        })),
                        Err(e) => skipped.push(json!({"url": asset.url, "error": e})),
                    }
                }
                Err(e) => skipped.push(json!({"url": asset.url, "error": e})),
            }
        }
    }
    json!({
        "ok": true,
        "url": page.url,
        "final_url": page.final_url,
        "saved": saved,
        "skipped": skipped,
        "javascript": "Les fichiers enregistrés sont le HTML initial et les ressources liées. Le rendu après JavaScript n'est pas capturé.",
        "hint": "Lis les fichiers avec read_project_file. Les images restent binaires."
    })
}

async fn resolve_workdir(pool: &PgPool, project_uuid: &str) -> std::result::Result<String, String> {
    let project: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT uuid, workdir FROM projects WHERE uuid = $1")
            .bind(project_uuid)
            .fetch_optional(pool)
            .await
            .map_err(|e| e.to_string())?;
    let Some((uuid, workdir_opt)) = project else {
        return Err(format!("Projet introuvable : {project_uuid}"));
    };
    let mut workdir_raw = workdir_opt.as_deref().unwrap_or("").trim().to_string();
    if workdir_raw.is_empty() {
        workdir_raw = format!("/data/devforge/applications/{uuid}");
        let _ = sqlx::query("UPDATE projects SET workdir = $1 WHERE uuid = $2")
            .bind(&workdir_raw)
            .bind(&uuid)
            .execute(pool)
            .await;
    }
    let workdir = devforge_deploy::resolve_project_workdir(&workdir_raw, &uuid);
    std::fs::create_dir_all(&workdir)
        .map_err(|e| format!("Impossible de créer le workdir : {e}"))?;
    Ok(workdir)
}

fn write_bytes(workdir: &str, rel: &str, bytes: &[u8]) -> std::result::Result<(), String> {
    let root = PathBuf::from(workdir);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let dest = root.join(rel);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let root_canon = root.canonicalize().unwrap_or(root.clone());
    if let Some(parent) = dest.parent() {
        let parent_canon = parent.canonicalize().unwrap_or(parent.to_path_buf());
        if !parent_canon.starts_with(&root_canon) {
            return Err("Chemin hors du projet.".into());
        }
    }
    std::fs::write(&dest, bytes).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn serve_site() -> String {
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
                let (ctype, body): (&str, &[u8]) = match path {
                    "/app.css" => ("text/css", b"body{color:red}"),
                    "/app.js" => ("application/javascript", b"console.log(1)"),
                    "/logo.png" => ("image/png", &[0x89, 0x50, 0x4e, 0x47, 0, 1, 2, 3]),
                    _ => (
                        "text/html",
                        br#"<html><head><title>Demo</title><link rel="stylesheet" href="/app.css"><script src="/app.js"></script></head><body><img src="/logo.png"><p>Hello</p></body></html>"#,
                    ),
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.write_all(body).await;
            }
        });
        format!("http://{addr}/")
    }

    #[tokio::test]
    async fn save_writes_html_css_js_and_png() {
        let url = serve_site().await;
        let dir = std::env::temp_dir().join(format!("df-web-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let policy = FetchPolicy::test_local(50_000);
        let out =
            save_into_workdir(dir.to_str().unwrap(), &url, "capture", true, policy, policy).await;
        assert_eq!(out["ok"], true, "{out}");
        let saved = out["saved"].as_array().unwrap();
        assert!(saved.len() >= 4, "{saved:?}");
        let html = std::fs::read_to_string(dir.join("capture/index.html")).unwrap();
        assert!(html.contains("Hello"));
        assert!(dir.join("capture/app.css").is_file());
        assert!(dir.join("capture/app.js").is_file());
        let png = std::fs::read(dir.join("capture/logo.png")).unwrap();
        assert_eq!(&png[..4], &[0x89, 0x50, 0x4e, 0x47]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_parent_paths() {
        assert!(safe_rel_path("../etc/passwd").is_err());
        assert!(safe_rel_path("/tmp/x").is_err());
        assert!(safe_rel_path("web-capture/site/index.html").is_ok());
    }
}
