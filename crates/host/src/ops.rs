use crate::jail::Jail;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

pub const MAX_READ_BYTES: usize = 256 * 1024;
pub const MAX_WRITE_BYTES: usize = 256 * 1024;
pub const MAX_LIST: usize = 500;
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;
pub const MAX_COMMAND_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum HostOp {
    Status,
    Exec {
        command: String,
        #[serde(default)]
        workdir: String,
        #[serde(default = "default_timeout")]
        timeout_secs: u64,
    },
    List {
        path: String,
    },
    Read {
        path: String,
    },
    Write {
        path: String,
        content: String,
    },
    Mkdir {
        path: String,
    },
    Move {
        from: String,
        to: String,
    },
    Delete {
        path: String,
        #[serde(default)]
        recursive: bool,
    },
    Grant {
        #[serde(default)]
        path: String,
        #[serde(default)]
        all: bool,
    },
}

fn default_timeout() -> u64 {
    30
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostReply {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(flatten)]
    pub data: Value,
}

impl HostReply {
    fn ok(data: Value) -> Self {
        Self {
            ok: true,
            error: None,
            data,
        }
    }

    fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(message.into()),
            data: json!({}),
        }
    }
}

pub async fn execute(jail: &Jail, op: HostOp) -> HostReply {
    match op {
        HostOp::Status => HostReply::ok(json!({
            "allowed_roots": jail.roots().iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
        })),
        HostOp::Exec {
            command,
            workdir,
            timeout_secs,
        } => exec_command(jail, &command, &workdir, timeout_secs).await,
        HostOp::List { path } => list_dir(jail, &path),
        HostOp::Read { path } => read_file(jail, &path),
        HostOp::Write { path, content } => write_file(jail, &path, &content),
        HostOp::Mkdir { path } => mkdir(jail, &path),
        HostOp::Move { from, to } => move_path(jail, &from, &to),
        HostOp::Delete { path, recursive } => delete_path(jail, &path, recursive),
        HostOp::Grant { .. } => HostReply::err("Grant doit être traité par le serveur hôte."),
    }
}

async fn exec_command(jail: &Jail, command: &str, workdir: &str, timeout_secs: u64) -> HostReply {
    let command = command.trim();
    if command.is_empty() {
        return HostReply::err("Commande vide.");
    }
    if command.len() > MAX_COMMAND_BYTES {
        return HostReply::err("Commande trop longue.");
    }
    let dir = match jail.workdir(workdir) {
        Ok(d) => d,
        Err(e) => return HostReply::err(e),
    };
    let timeout = timeout_secs.clamp(1, 120);
    let mut cmd = host_shell(command);
    cmd.current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return HostReply::err(format!("Impossible de lancer la commande : {e}")),
    };
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let waited = tokio::time::timeout(Duration::from_secs(timeout), child.wait()).await;
    let status = match waited {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return HostReply::err(format!("Commande interrompue : {e}")),
        Err(_) => {
            let _ = child.kill().await;
            return HostReply::err(format!("Délai dépassé ({timeout} s), commande arrêtée."));
        }
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    if let Some(mut pipe) = stdout.take() {
        let _ = pipe.read_to_end(&mut out).await;
    }
    if let Some(mut pipe) = stderr.take() {
        let _ = pipe.read_to_end(&mut err).await;
    }
    let mut text = String::from_utf8_lossy(&out).into_owned();
    if !err.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&String::from_utf8_lossy(&err));
    }
    let clipped = clip_bytes(&text, MAX_OUTPUT_BYTES);
    let code = status.code().unwrap_or(1);
    HostReply::ok(json!({
        "exit_code": code,
        "output": clipped,
        "workdir": dir.display().to_string(),
        "ok_exit": status.success(),
    }))
    .with_ok(status.success())
}

impl HostReply {
    fn with_ok(mut self, ok: bool) -> Self {
        self.ok = ok;
        if !ok && self.error.is_none() {
            self.error = Some("La commande s'est terminée avec un code non nul.".into());
        }
        self
    }
}

fn list_dir(jail: &Jail, path: &str) -> HostReply {
    let dir = match jail.existing(path) {
        Ok(p) => p,
        Err(e) => return HostReply::err(e),
    };
    if !dir.is_dir() {
        return HostReply::err("Ce chemin n'est pas un dossier.");
    }
    let mut entries = Vec::new();
    let read = match std::fs::read_dir(&dir) {
        Ok(r) => r,
        Err(e) => return HostReply::err(format!("Lecture du dossier impossible : {e}")),
    };
    for item in read {
        if entries.len() >= MAX_LIST {
            break;
        }
        let Ok(item) = item else { continue };
        let meta = item.metadata().ok();
        let kind = if meta.as_ref().map(|m| m.is_dir()).unwrap_or(false) {
            "dir"
        } else if meta.as_ref().map(|m| m.is_file()).unwrap_or(false) {
            "file"
        } else {
            "other"
        };
        entries.push(json!({
            "name": item.file_name().to_string_lossy(),
            "kind": kind,
            "size": meta.as_ref().map(|m| m.len()).unwrap_or(0),
        }));
    }
    entries.sort_by(|a, b| {
        a.get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .cmp(b.get("name").and_then(|v| v.as_str()).unwrap_or(""))
    });
    HostReply::ok(json!({
        "path": dir.display().to_string(),
        "entries": entries,
        "truncated": entries.len() >= MAX_LIST,
    }))
}

fn read_file(jail: &Jail, path: &str) -> HostReply {
    let file = match jail.existing(path) {
        Ok(p) => p,
        Err(e) => return HostReply::err(e),
    };
    if !file.is_file() {
        return HostReply::err("Ce chemin n'est pas un fichier.");
    }
    let meta = match std::fs::metadata(&file) {
        Ok(m) => m,
        Err(e) => return HostReply::err(format!("Fichier illisible : {e}")),
    };
    if meta.len() as usize > MAX_READ_BYTES {
        return HostReply::err(format!(
            "Fichier trop volumineux ({} octets, max {MAX_READ_BYTES}).",
            meta.len()
        ));
    }
    match std::fs::read(&file) {
        Ok(bytes) => {
            let content = String::from_utf8_lossy(&bytes).into_owned();
            HostReply::ok(json!({
                "path": file.display().to_string(),
                "content": content,
                "bytes": bytes.len(),
            }))
        }
        Err(e) => HostReply::err(format!("Lecture impossible : {e}")),
    }
}

fn write_file(jail: &Jail, path: &str, content: &str) -> HostReply {
    if content.len() > MAX_WRITE_BYTES {
        return HostReply::err(format!(
            "Contenu trop volumineux (max {MAX_WRITE_BYTES} octets)."
        ));
    }
    let file = match jail.creatable(path) {
        Ok(p) => p,
        Err(e) => return HostReply::err(e),
    };
    if file.is_dir() {
        return HostReply::err("Ce chemin est un dossier.");
    }
    match std::fs::write(&file, content.as_bytes()) {
        Ok(()) => HostReply::ok(json!({
            "path": file.display().to_string(),
            "bytes": content.len(),
        })),
        Err(e) => HostReply::err(format!("Écriture impossible : {e}")),
    }
}

fn mkdir(jail: &Jail, path: &str) -> HostReply {
    let dir = match jail.creatable(path) {
        Ok(p) => p,
        Err(e) => return HostReply::err(e),
    };
    if dir.exists() {
        if dir.is_dir() {
            return HostReply::ok(json!({ "path": dir.display().to_string(), "created": false }));
        }
        return HostReply::err("Un fichier existe déjà à ce chemin.");
    }
    match std::fs::create_dir(&dir) {
        Ok(()) => HostReply::ok(json!({ "path": dir.display().to_string(), "created": true })),
        Err(e) => HostReply::err(format!("Création du dossier impossible : {e}")),
    }
}

fn move_path(jail: &Jail, from: &str, to: &str) -> HostReply {
    let src = match jail.existing(from) {
        Ok(p) => p,
        Err(e) => return HostReply::err(e),
    };
    if jail.is_root(&src) {
        return HostReply::err("On ne déplace pas un dossier autorisé lui-même.");
    }
    let dest = match jail.creatable(to) {
        Ok(p) => p,
        Err(e) => return HostReply::err(e),
    };
    if dest.exists() {
        return HostReply::err("La destination existe déjà.");
    }
    match std::fs::rename(&src, &dest) {
        Ok(()) => HostReply::ok(json!({
            "from": src.display().to_string(),
            "to": dest.display().to_string(),
        })),
        Err(e) => HostReply::err(format!("Déplacement impossible : {e}")),
    }
}

fn delete_path(jail: &Jail, path: &str, recursive: bool) -> HostReply {
    let target = match jail.existing(path) {
        Ok(p) => p,
        Err(e) => return HostReply::err(e),
    };
    if jail.is_root(&target) {
        return HostReply::err("On ne supprime pas un dossier autorisé lui-même.");
    }
    let result = if target.is_dir() {
        if recursive {
            std::fs::remove_dir_all(&target)
        } else {
            std::fs::remove_dir(&target)
        }
    } else {
        std::fs::remove_file(&target)
    };
    match result {
        Ok(()) => HostReply::ok(json!({ "path": target.display().to_string() })),
        Err(e) => HostReply::err(format!("Suppression impossible : {e}")),
    }
}

fn host_shell(command: &str) -> Command {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("cmd");
        cmd.arg("/C").arg(command);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new("sh");
        cmd.arg("-lc").arg(command);
        cmd
    }
}

fn clip_bytes(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}
