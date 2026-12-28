use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostConfig {
    pub socket: PathBuf,
    pub token_file: PathBuf,
    pub allowed_roots: Vec<PathBuf>,
}

pub fn load_config(path: &Path) -> Result<HostConfig, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("lecture de {} : {e}", path.display()))?;
    let cfg: HostConfig = serde_json::from_str(&raw)
        .map_err(|e| format!("configuration invalide ({}) : {e}", path.display()))?;
    if cfg.allowed_roots.is_empty() {
        return Err("allowed_roots est vide : indique au moins un dossier autorisé.".into());
    }
    if cfg.socket.as_os_str().is_empty() || cfg.token_file.as_os_str().is_empty() {
        return Err("socket et token_file sont obligatoires.".into());
    }
    Ok(cfg)
}

pub fn write_config(path: &Path, cfg: &HostConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let raw = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    std::fs::write(path, raw).map_err(|e| e.to_string())?;
    Ok(())
}
