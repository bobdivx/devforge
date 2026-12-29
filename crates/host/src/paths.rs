use crate::ipc;
use std::path::{Path, PathBuf};

/// Emplacements où DevForge cherche le canal de l'agent hôte.
///
/// Unix : socket de domaine dans le volume de données, `/data/host/` ou le
/// dossier XDG. Windows : named pipe local, jamais un port TCP.
pub fn candidate_sockets() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(explicit) = std::env::var("DEVFORGE_HOST_SOCKET") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            out.push(PathBuf::from(trimmed));
        }
    }
    #[cfg(unix)]
    {
        if let Ok(data) = std::env::var("DEVFORGE_DATA_DIR") {
            let trimmed = data.trim();
            if !trimmed.is_empty() {
                out.push(PathBuf::from(trimmed).join("host").join("host.sock"));
            }
        }
        out.push(PathBuf::from("/data/host/host.sock"));
        if let Some(home) = real_home() {
            out.push(home.join(".local/share/devforge-host/host.sock"));
        }
    }
    #[cfg(windows)]
    {
        out.push(PathBuf::from(r"\\.\pipe\devforge-host"));
    }
    out
}

pub fn token_path_for(socket: &Path) -> PathBuf {
    if let Ok(explicit) = std::env::var("DEVFORGE_HOST_TOKEN_FILE") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    #[cfg(windows)]
    {
        if is_windows_pipe(socket) {
            if let Some(path) = windows_token_candidates().into_iter().find(|p| p.exists()) {
                return path;
            }
            if let Some(path) = windows_token_candidates().into_iter().next() {
                return path;
            }
        }
    }
    socket
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("token")
}

/// Dans un Flatpak, `HOME` peut rester le dossier personnel réel.
/// On le préfère à `XDG_DATA_HOME`, qui pointe vers le bac à sable.
fn real_home() -> Option<PathBuf> {
    for key in ["DEVFORGE_HOST_HOME", "HOME", "USERPROFILE"] {
        if let Ok(home) = std::env::var(key) {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed));
            }
        }
    }
    None
}

pub fn discover_socket() -> Option<PathBuf> {
    candidate_sockets()
        .into_iter()
        .find(|p| ipc::endpoint_available(p))
}

#[cfg(windows)]
fn is_windows_pipe(socket: &Path) -> bool {
    let raw = socket.to_string_lossy().replace('/', "\\");
    raw.to_ascii_lowercase().starts_with(r"\\.\pipe\")
}

#[cfg(windows)]
fn windows_token_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(data) = std::env::var("DEVFORGE_DATA_DIR") {
        let trimmed = data.trim();
        if !trimmed.is_empty() {
            out.push(PathBuf::from(trimmed).join("host").join("token"));
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let trimmed = local.trim();
        if !trimmed.is_empty() {
            out.push(
                PathBuf::from(trimmed)
                    .join("DevForge")
                    .join("host")
                    .join("token"),
            );
        }
    }
    if let Some(home) = real_home() {
        out.push(home.join(".local/share/devforge-host/token"));
    }
    out
}

pub fn default_config_path() -> PathBuf {
    if let Ok(p) = std::env::var("DEVFORGE_HOST_CONFIG") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    #[cfg(windows)]
    {
        if let Ok(data) = std::env::var("DEVFORGE_DATA_DIR") {
            let trimmed = data.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join("host").join("config.json");
            }
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let trimmed = local.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed)
                    .join("DevForge")
                    .join("host")
                    .join("config.json");
            }
        }
        PathBuf::from(r"C:\ProgramData\DevForge\host\config.json")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/etc/devforge-host/config.json")
    }
}
