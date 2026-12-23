//! Validation et plan de lancement des serveurs MCP `stdio`.
//!
//! Les processus sont toujours lancés en argv direct (jamais `sh -c`).
//! L'environnement enfant est vidé puis reconstruit : PATH/HOME minimaux
//! + variables explicitement configurées.

use crate::McpServerConfig;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const SHELLS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "fish",
    "csh",
    "ksh",
    "cmd",
    "cmd.exe",
    "powershell",
    "powershell.exe",
    "pwsh",
    "pwsh.exe",
];

const BLOCKED_ENV_KEYS: &[&str] = &[
    "DATABASE_URL",
    "ZIMAOS_SSH_PASSWORD",
    "DEVFORGE_SECRET_KEY",
    "DEVFORGE_SSH_KEY",
];

const SAFE_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StdioIsolation {
    Auto,
    Docker,
    Local,
}

impl StdioIsolation {
    pub fn from_env() -> Self {
        match std::env::var("DEVFORGE_MCP_STDIO_ISOLATION")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "docker" => Self::Docker,
            "local" => Self::Local,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchPlan {
    pub program: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub isolation: &'static str,
    pub container_name: Option<String>,
    pub workdir: PathBuf,
}

pub fn is_stdio(server: &McpServerConfig) -> bool {
    server.transport.eq_ignore_ascii_case("stdio")
        || server
            .command
            .as_deref()
            .map(|c| !c.trim().is_empty())
            .unwrap_or(false)
        || server
            .docker_image
            .as_deref()
            .map(|c| !c.trim().is_empty())
            .unwrap_or(false)
}

pub fn command_basename(command: &str) -> String {
    Path::new(command.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(command)
        .to_ascii_lowercase()
}

fn looks_like_shell_injection(value: &str) -> bool {
    value.contains('\0')
        || value.contains('\n')
        || value.contains('\r')
        || value.contains('`')
        || value.contains("$(")
        || value.contains("${")
}

pub fn validate_stdio_config(server: &McpServerConfig) -> Result<(), String> {
    let command = server.command.as_deref().unwrap_or("").trim();
    let image = server.docker_image.as_deref().unwrap_or("").trim();
    if command.is_empty() && image.is_empty() {
        return Err("Commande ou image Docker requise pour un serveur stdio.".into());
    }
    if !command.is_empty() {
        if looks_like_shell_injection(command) {
            return Err("Commande refusée : caractères d'injection détectés.".into());
        }
        let base = command_basename(command);
        if SHELLS.contains(&base.as_str()) {
            return Err(
                "Les shells (sh, bash, …) sont refusés. Indique le binaire directement, sans `sh -c`."
                    .into(),
            );
        }
        if command.contains(' ') && !command.starts_with('/') {
            return Err(
                "La commande doit être un seul exécutable (npx, uvx, python3…). Place les arguments dans args."
                    .into(),
            );
        }
        if base == "docker" {
            validate_docker_cli_args(&server.args)?;
        }
    }
    if !image.is_empty() {
        if looks_like_shell_injection(image) || image.contains(' ') {
            return Err("Image Docker invalide.".into());
        }
        if image.starts_with('-') {
            return Err("Image Docker invalide.".into());
        }
    }
    for arg in &server.args {
        if looks_like_shell_injection(arg) {
            return Err("Argument refusé : caractères d'injection détectés.".into());
        }
        if arg == "-c" && SHELLS.contains(&command_basename(command).as_str()) {
            return Err("Passage par un shell refusé.".into());
        }
    }
    for (k, v) in &server.env {
        if k.trim().is_empty() || k.contains('=') || k.contains('\0') {
            return Err(format!("Nom de variable d'environnement invalide : {k}"));
        }
        if looks_like_shell_injection(v) {
            return Err(format!("Valeur d'environnement refusée pour {k}."));
        }
        if BLOCKED_ENV_KEYS.iter().any(|b| k.eq_ignore_ascii_case(b)) {
            return Err(format!(
                "La variable {k} est un secret interne DevForge et ne peut pas être injectée."
            ));
        }
    }
    Ok(())
}

fn validate_docker_cli_args(args: &[String]) -> Result<(), String> {
    let joined = args.join(" ").to_ascii_lowercase();
    for banned in [
        "--privileged",
        "--pid=host",
        "--network=host",
        "--network host",
        "--cap-add",
        "--userns=host",
        "-v /:/",
        "--volume /:/",
        "--mount type=bind,src=/",
    ] {
        if joined.contains(banned) {
            return Err(format!("Option Docker refusée : {banned}"));
        }
    }
    if args.iter().any(|a| a == "-c" || a == "--command") {
        return Err("docker avec shell interne refusé.".into());
    }
    Ok(())
}

pub fn sanitized_child_env(
    user_env: &HashMap<String, String>,
    home: &Path,
) -> HashMap<String, String> {
    let mut env = HashMap::new();
    env.insert("PATH".into(), SAFE_PATH.into());
    env.insert("HOME".into(), home.display().to_string());
    env.insert("LANG".into(), "C.UTF-8".into());
    env.insert("LC_ALL".into(), "C.UTF-8".into());
    env.insert("TERM".into(), "dumb".into());
    for (k, v) in user_env {
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        if matches!(
            key.to_ascii_uppercase().as_str(),
            "PATH" | "HOME" | "LD_PRELOAD" | "LD_LIBRARY_PATH"
        ) {
            continue;
        }
        if BLOCKED_ENV_KEYS.iter().any(|b| key.eq_ignore_ascii_case(b)) {
            continue;
        }
        env.insert(key.to_string(), v.clone());
    }
    env
}

pub fn runtime_image_for(command: &str) -> Option<&'static str> {
    match command_basename(command).as_str() {
        "npx" | "node" | "npm" => Some("node:22-bookworm-slim"),
        "uvx" | "uv" => Some("ghcr.io/astral-sh/uv:python3.12-bookworm-slim"),
        "python" | "python3" => Some("python:3.12-slim-bookworm"),
        _ => None,
    }
}

pub fn container_name_for(server_id: &str) -> String {
    let safe: String = server_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("devforge-mcp-{safe}")
}

pub fn build_docker_args(
    server: &McpServerConfig,
    image: &str,
    inner_program: Option<&str>,
    inner_args: &[String],
    env: &HashMap<String, String>,
) -> Vec<String> {
    let name = container_name_for(&server.id);
    let mut args = vec![
        "run".into(),
        "-i".into(),
        "--rm".into(),
        "--name".into(),
        name,
        "--cap-drop=ALL".into(),
        "--security-opt=no-new-privileges".into(),
        "--memory=512m".into(),
        "--cpus=1".into(),
        "--network=bridge".into(),
        "--pids-limit=256".into(),
    ];
    let mut keys: Vec<_> = env.keys().cloned().collect();
    keys.sort();
    for k in keys {
        if matches!(k.as_str(), "PATH" | "HOME" | "LANG" | "LC_ALL" | "TERM") {
            continue;
        }
        // `-e KEY` without a value: Docker inherits from the CLI process env,
        // so secrets never appear on the `docker run` argv / `ps` listing.
        args.push("-e".into());
        args.push(k);
    }
    args.push(image.to_string());
    if let Some(program) = inner_program {
        if !program.is_empty() {
            args.push(program.to_string());
        }
    }
    args.extend(inner_args.iter().cloned());
    args
}

pub fn plan_launch(
    server: &McpServerConfig,
    isolation: StdioIsolation,
    docker_ok: bool,
    workdir: PathBuf,
) -> Result<LaunchPlan, String> {
    validate_stdio_config(server)?;
    std::fs::create_dir_all(&workdir).map_err(|e| format!("HOME stdio: {e}"))?;
    let env = sanitized_child_env(&server.env, &workdir);
    let command = server.command.as_deref().unwrap_or("").trim().to_string();
    let image = server
        .docker_image
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_string();

    let want_docker = match isolation {
        StdioIsolation::Local => false,
        StdioIsolation::Docker => true,
        StdioIsolation::Auto => {
            docker_ok && (!image.is_empty() || runtime_image_for(&command).is_some())
        }
    };

    if isolation == StdioIsolation::Docker && !docker_ok {
        return Err("Docker est requis pour ce serveur stdio mais n'est pas disponible.".into());
    }

    if want_docker {
        let (docker_image, inner_program, inner_args) = if !image.is_empty() {
            (
                image,
                if command.is_empty() {
                    None
                } else {
                    Some(command.clone())
                },
                server.args.clone(),
            )
        } else if command_basename(&command) == "docker" {
            return plan_user_docker_cli(server, env, workdir);
        } else {
            let runtime = runtime_image_for(&command).ok_or_else(|| {
                "Pas d'image runtime pour cette commande. Indique une image Docker.".to_string()
            })?;
            (
                runtime.to_string(),
                Some(command.clone()),
                server.args.clone(),
            )
        };
        let args = build_docker_args(
            server,
            &docker_image,
            inner_program.as_deref(),
            &inner_args,
            &env,
        );
        return Ok(LaunchPlan {
            program: "docker".into(),
            args,
            env,
            isolation: "docker",
            container_name: Some(container_name_for(&server.id)),
            workdir,
        });
    }

    if command.is_empty() {
        return Err(
            "Docker indisponible : fournis une commande locale (npx, uvx, python3) ou active Docker."
                .into(),
        );
    }
    if command_basename(&command) == "docker" {
        return Err("Le lancement via docker nécessite le mode conteneur.".into());
    }
    Ok(LaunchPlan {
        program: command,
        args: server.args.clone(),
        env,
        isolation: "local",
        container_name: None,
        workdir,
    })
}

fn plan_user_docker_cli(
    server: &McpServerConfig,
    env: HashMap<String, String>,
    workdir: PathBuf,
) -> Result<LaunchPlan, String> {
    validate_docker_cli_args(&server.args)?;
    let mut args = server.args.clone();
    if args.first().map(|s| s.as_str()) != Some("run") {
        return Err("Seule la sous-commande `docker run` est autorisée pour un MCP stdio.".into());
    }
    // Force isolation flags even if the pasted config omitted them.
    let inject = [
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "--memory=512m",
        "--cpus=1",
        "--network=bridge",
    ];
    for flag in inject {
        if !args
            .iter()
            .any(|a| a == flag || a.starts_with(&format!("{flag}=")))
        {
            args.insert(1, flag.into());
        }
    }
    if !args.iter().any(|a| a == "-i" || a == "--interactive") {
        args.insert(1, "-i".into());
    }
    if !args.iter().any(|a| a == "--rm") {
        args.insert(1, "--rm".into());
    }
    let name = container_name_for(&server.id);
    if !args.iter().any(|a| a == "--name") {
        args.insert(1, name.clone());
        args.insert(1, "--name".into());
    }
    // User env is inherited by `docker` after env_clear, then forwarded with `-e KEY`.
    for k in env.keys() {
        if matches!(k.as_str(), "PATH" | "HOME" | "LANG" | "LC_ALL" | "TERM") {
            continue;
        }
        args.insert(1, k.clone());
        args.insert(1, "-e".into());
    }
    Ok(LaunchPlan {
        program: "docker".into(),
        args,
        env,
        isolation: "docker",
        container_name: Some(name),
        workdir,
    })
}

pub fn redact_stdio_text(text: &str, secrets: &HashMap<String, String>) -> String {
    let mut out = devforge_shared::log_redact::redact_log_text(text);
    for value in secrets.values() {
        if value.len() >= 4 && out.contains(value) {
            out = out.replace(value, "***");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stdio_cfg(command: &str, args: &[&str]) -> McpServerConfig {
        McpServerConfig {
            id: "mcp_test".into(),
            name: "local".into(),
            enabled: true,
            transport: "stdio".into(),
            command: Some(command.into()),
            args: args.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn rejects_shell_and_injection() {
        let mut cfg = stdio_cfg("sh", &["-c", "npx foo"]);
        assert!(validate_stdio_config(&cfg).is_err());
        cfg = stdio_cfg("npx", &["-y", "pkg; rm -rf /"]);
        // `;` alone is not shell-interpreted because argv is direct, but `$()` is.
        cfg.args = vec!["$(reboot)".into()];
        assert!(validate_stdio_config(&cfg).is_err());
        cfg = stdio_cfg("npx", &["-y", "@modelcontextprotocol/server-filesystem"]);
        assert!(validate_stdio_config(&cfg).is_ok());
    }

    #[test]
    fn child_env_never_keeps_host_secrets() {
        let mut user = HashMap::new();
        user.insert("API_TOKEN".into(), "configured-secret-value".into());
        user.insert("DATABASE_URL".into(), "postgres://leak".into());
        let env = sanitized_child_env(&user, Path::new("/tmp/mcp-home"));
        assert_eq!(
            env.get("API_TOKEN").map(String::as_str),
            Some("configured-secret-value")
        );
        assert!(!env.contains_key("DATABASE_URL"));
        assert_eq!(env.get("PATH").map(String::as_str), Some(SAFE_PATH));
        assert!(!env.contains_key("ZIMAOS_SSH_PASSWORD"));
    }

    #[test]
    fn docker_plan_uses_safe_flags() {
        let mut cfg = stdio_cfg("npx", &["-y", "@modelcontextprotocol/server-memory"]);
        cfg.env
            .insert("API_TOKEN".into(), "configured-secret-value".into());
        let plan = plan_launch(
            &cfg,
            StdioIsolation::Docker,
            true,
            std::env::temp_dir().join("devforge-mcp-plan-test"),
        )
        .unwrap();
        assert_eq!(plan.program, "docker");
        assert!(plan.args.contains(&"--cap-drop=ALL".into()));
        assert!(plan
            .args
            .contains(&"--security-opt=no-new-privileges".into()));
        assert!(plan.args.contains(&"--memory=512m".into()));
        assert!(plan.args.iter().any(|a| a == "node:22-bookworm-slim"));
        assert!(plan.args.iter().any(|a| a == "npx"));
        assert!(plan
            .args
            .windows(2)
            .any(|w| w[0] == "-e" && w[1] == "API_TOKEN"));
        let joined = plan.args.join(" ");
        assert!(!joined.contains("--privileged"));
        assert!(
            !joined.contains("configured-secret-value"),
            "secret leaked on docker argv: {joined}"
        );
        assert_eq!(
            plan.env.get("API_TOKEN").map(String::as_str),
            Some("configured-secret-value")
        );
    }

    #[test]
    fn local_plan_spawns_argv_directly() {
        let cfg = stdio_cfg("python3", &["mock.py"]);
        let plan = plan_launch(
            &cfg,
            StdioIsolation::Local,
            false,
            std::env::temp_dir().join("devforge-mcp-local-plan"),
        )
        .unwrap();
        assert_eq!(plan.program, "python3");
        assert_eq!(plan.args, vec!["mock.py"]);
        assert_eq!(plan.isolation, "local");
        assert!(!plan.env.contains_key("DATABASE_URL"));
    }
}
