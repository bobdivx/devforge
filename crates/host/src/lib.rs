//! Agent hôte DevForge.
//!
//! Le serveur DevForge tourne souvent dans un conteneur Docker ou un Flatpak.
//! Cet agent tourne sur la machine réelle. Sous Unix il n'écoute que sur un
//! socket de domaine ; sous Windows, uniquement sur un named pipe local.
//! Une requête n'est acceptée que si elle porte le jeton local. Les chemins
//! sont bornés aux dossiers autorisés de sa configuration.

mod client;
mod config;
mod ipc;
mod jail;
mod ops;
mod paths;
mod server;
#[cfg(windows)]
mod winsec;

pub use client::{call, call_at, discover, probe, HostEndpoint};
pub use config::{load_config, write_config, HostConfig};
pub use jail::Jail;
pub use ops::{execute, HostOp, HostReply, MAX_READ_BYTES, MAX_WRITE_BYTES};
pub use paths::{candidate_sockets, default_config_path, token_path_for};
pub use server::{serve, serve_with_shutdown};

/// Comparaison en temps constant. Une longueur différente échoue tout de suite.
pub fn token_eq(provided: &str, expected: &str) -> bool {
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    if a.len() != b.len() || a.is_empty() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn read_token(path: &std::path::Path) -> std::io::Result<String> {
    let raw = std::fs::read_to_string(path)?;
    Ok(raw.trim().to_string())
}

/// Restreint un fichier secret au propriétaire (0600 Unix, DACL Windows).
pub fn restrict_secret_file(path: &std::path::Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(windows)]
    {
        winsec::restrict_path_to_owner(path)?;
    }
    let _ = path;
    Ok(())
}
