//! Agent hôte : canal local + jeton. Aucune écoute TCP.

use devforge_host::{
    default_config_path, load_config, restrict_secret_file, serve, write_config, HostConfig,
};
use std::path::PathBuf;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("serve");
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    let result = match cmd {
        "serve" => {
            let config = flag(rest, "--config")
                .map(PathBuf::from)
                .unwrap_or_else(default_config_path);
            match load_config(&config) {
                Ok(cfg) => serve(cfg).await,
                Err(e) => Err(e),
            }
        }
        "init" => init_from_args(rest),
        _ => Err("Usage : devforge-host serve --config FICHIER | devforge-host init --config FICHIER --socket CHEMIN --token-file CHEMIN --allow DOSSIER".into()),
    };
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].as_str())
}

fn init_from_args(args: &[String]) -> Result<(), String> {
    let config = flag(args, "--config").ok_or_else(|| "Argument manquant : --config".to_string())?;
    let socket = flag(args, "--socket").ok_or_else(|| "Argument manquant : --socket".to_string())?;
    let token_file =
        flag(args, "--token-file").ok_or_else(|| "Argument manquant : --token-file".to_string())?;
    let mut roots = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--allow" {
            let value = args
                .get(i + 1)
                .ok_or_else(|| "--allow demande un dossier".to_string())?;
            roots.push(PathBuf::from(value));
            i += 2;
            continue;
        }
        i += 1;
    }
    if roots.is_empty() {
        return Err("Indique au moins un --allow DOSSIER.".into());
    }
    let cfg = HostConfig {
        socket: PathBuf::from(socket),
        token_file: PathBuf::from(token_file),
        allowed_roots: roots,
    };
    if let Some(parent) = cfg.token_file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if !cfg.token_file.exists() {
        let token = random_token()?;
        std::fs::write(&cfg.token_file, format!("{token}\n")).map_err(|e| e.to_string())?;
        restrict_secret_file(&cfg.token_file)?;
    }
    write_config(std::path::Path::new(config), &cfg)?;
    restrict_secret_file(std::path::Path::new(config))?;
    Ok(())
}

fn random_token() -> Result<String, String> {
    let mut buf = [0u8; 32];
    getrandom::getrandom(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}
