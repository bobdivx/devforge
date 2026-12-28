use std::path::{Path, PathBuf};

/// Emplacements où DevForge cherche le socket de l'agent hôte.
///
/// Docker : le volume de données est déjà monté, le socket vit dans `…/host/`.
/// Flatpak : le dossier personnel réel reste visible grâce à `--filesystem=home`.
pub fn candidate_sockets() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(explicit) = std::env::var("DEVFORGE_HOST_SOCKET") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            out.push(PathBuf::from(trimmed));
        }
    }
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
    out
}

pub fn token_path_for(socket: &Path) -> PathBuf {
    if let Ok(explicit) = std::env::var("DEVFORGE_HOST_TOKEN_FILE") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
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
    for key in ["DEVFORGE_HOST_HOME", "HOME"] {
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
    candidate_sockets().into_iter().find(|p| p.exists())
}
