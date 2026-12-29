use devforge_host::{serve_with_shutdown, write_config, HostConfig, HostOp};
use std::path::PathBuf;
use std::time::Duration;

#[tokio::test]
async fn rejects_missing_token_and_honors_jail() {
    let root = temp_dir("root");
    let state = temp_dir("state");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    let token_file = state.join("token");
    std::fs::write(&token_file, "0123456789abcdef0123456789abcdef\n").unwrap();
    let socket = test_endpoint(&state);
    let cfg_path = state.join("config.json");
    let cfg = HostConfig {
        socket: socket.clone(),
        token_file: token_file.clone(),
        allowed_roots: vec![root.clone()],
    };
    write_config(&cfg_path, &cfg).unwrap();

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let cfg_clone = cfg.clone();
    let server = tokio::spawn(async move {
        serve_with_shutdown(cfg_clone, async move {
            let _ = stop_rx.await;
        })
        .await
    });

    wait_for_endpoint(&socket).await;

    let denied = raw_call(&socket, None, r#"{"op":"status"}"#).await;
    assert!(denied.contains("401"), "{denied}");

    let bad = raw_call(&socket, Some("wrong-token-wrong-token"), r#"{"op":"status"}"#).await;
    assert!(bad.contains("401"), "{bad}");

    let ok = devforge_host::call(
        &devforge_host::HostEndpoint {
            socket: socket.clone(),
            token: "0123456789abcdef0123456789abcdef".into(),
        },
        &HostOp::Status,
    )
    .await
    .unwrap();
    assert!(ok.ok, "{ok:?}");

    let note = root.join("note.txt");
    let wrote = devforge_host::call(
        &devforge_host::HostEndpoint {
            socket: socket.clone(),
            token: "0123456789abcdef0123456789abcdef".into(),
        },
        &HostOp::Write {
            path: note.display().to_string(),
            content: "bonjour".into(),
        },
    )
    .await
    .unwrap();
    assert!(wrote.ok, "{wrote:?}");

    let read = devforge_host::call(
        &devforge_host::HostEndpoint {
            socket: socket.clone(),
            token: "0123456789abcdef0123456789abcdef".into(),
        },
        &HostOp::Read {
            path: note.display().to_string(),
        },
    )
    .await
    .unwrap();
    assert!(read.ok, "{read:?}");
    assert_eq!(read.data.get("content").and_then(|v| v.as_str()), Some("bonjour"));

    let escaped = devforge_host::call(
        &devforge_host::HostEndpoint {
            socket: socket.clone(),
            token: "0123456789abcdef0123456789abcdef".into(),
        },
        &HostOp::Read {
            path: outside_secret_path(),
        },
    )
    .await
    .unwrap();
    assert!(!escaped.ok);
    assert!(escaped
        .error
        .unwrap_or_default()
        .contains("hors des dossiers"));

    let ran = devforge_host::call(
        &devforge_host::HostEndpoint {
            socket: socket.clone(),
            token: "0123456789abcdef0123456789abcdef".into(),
        },
        &HostOp::Exec {
            command: workdir_command(),
            workdir: root.display().to_string(),
            timeout_secs: 5,
        },
    )
    .await
    .unwrap();
    assert!(ran.ok, "{ran:?}");
    let output = ran.data.get("output").and_then(|v| v.as_str()).unwrap_or("");
    assert!(
        output.contains(root.file_name().unwrap().to_str().unwrap()),
        "{output}"
    );

    let _ = stop_tx.send(());
    let _ = server.await;
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&state);
}

#[cfg(windows)]
#[tokio::test]
async fn windows_rejects_device_unc_ads_and_junction_escape() {
    let root = temp_dir("wroot");
    let state = temp_dir("wstate");
    let outside = temp_dir("woutside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "secret").unwrap();
    let token_file = state.join("token");
    std::fs::write(&token_file, "0123456789abcdef0123456789abcdef\n").unwrap();
    let socket = test_endpoint(&state);
    let cfg = HostConfig {
        socket: socket.clone(),
        token_file,
        allowed_roots: vec![root.clone()],
    };
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let cfg_clone = cfg.clone();
    let server = tokio::spawn(async move {
        serve_with_shutdown(cfg_clone, async move {
            let _ = stop_rx.await;
        })
        .await
    });
    wait_for_endpoint(&socket).await;

    let endpoint = devforge_host::HostEndpoint {
        socket: socket.clone(),
        token: "0123456789abcdef0123456789abcdef".into(),
    };

    for path in [
        r"\\.\C:\Windows\System32\drivers\etc\hosts".to_string(),
        r"\\?\C:\Windows\System32\drivers\etc\hosts".to_string(),
        format!("{}\\note.txt:hidden", root.display()),
        format!("{}\\NUL", root.display()),
        r"\\localhost\C$\Windows\System32\drivers\etc\hosts".to_string(),
        r"\\127.0.0.1\C$\Windows\System32\drivers\etc\hosts".to_string(),
        other_drive_path(),
    ] {
        let reply = devforge_host::call(
            &endpoint,
            &HostOp::Read { path: path.clone() },
        )
        .await
        .unwrap();
        assert!(!reply.ok, "{path} {:?}", reply);
    }

    let junction = root.join("escape-junc");
    let linked = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &junction.to_string_lossy(),
            &outside.to_string_lossy(),
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if linked {
        let reply = devforge_host::call(
            &endpoint,
            &HostOp::Read {
                path: junction.join("secret.txt").display().to_string(),
            },
        )
        .await
        .unwrap();
        assert!(!reply.ok, "{reply:?}");
        let err = reply.error.unwrap_or_default();
        assert!(
            err.contains("hors des dossiers") || err.contains("introuvable"),
            "{err}"
        );
    }

    let _ = stop_tx.send(());
    let _ = server.await;
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&state);
    let _ = std::fs::remove_dir_all(&outside);
}

async fn wait_for_endpoint(socket: &PathBuf) {
    for _ in 0..50 {
        if endpoint_ready(socket).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("canal absent : {}", socket.display());
}

async fn endpoint_ready(socket: &PathBuf) -> bool {
    raw_call(socket, None, r#"{"op":"status"}"#)
        .await
        .contains("HTTP/1.1")
}

async fn raw_call(socket: &PathBuf, token: Option<&str>, body: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = match connect_raw(socket).await {
        Ok(s) => s,
        Err(_) => return String::new(),
    };
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let req = format!(
        "POST /v1/op HTTP/1.1\r\nHost: localhost\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if stream.write_all(req.as_bytes()).await.is_err() {
        return String::new();
    }
    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw).await;
    String::from_utf8_lossy(&raw).into_owned()
}

async fn connect_raw(socket: &PathBuf) -> std::io::Result<RawClient> {
    #[cfg(unix)]
    {
        Ok(RawClient::Unix(tokio::net::UnixStream::connect(socket).await?))
    }
    #[cfg(windows)]
    {
        let name = socket.to_string_lossy().into_owned();
        let client = tokio::net::windows::named_pipe::ClientOptions::new().open(&name)?;
        Ok(RawClient::Pipe(client))
    }
}

enum RawClient {
    #[cfg(unix)]
    Unix(tokio::net::UnixStream),
    #[cfg(windows)]
    Pipe(tokio::net::windows::named_pipe::NamedPipeClient),
}

impl tokio::io::AsyncRead for RawClient {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            #[cfg(unix)]
            RawClient::Unix(s) => std::pin::Pin::new(s).poll_read(cx, buf),
            #[cfg(windows)]
            RawClient::Pipe(s) => std::pin::Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl tokio::io::AsyncWrite for RawClient {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match &mut *self {
            #[cfg(unix)]
            RawClient::Unix(s) => std::pin::Pin::new(s).poll_write(cx, buf),
            #[cfg(windows)]
            RawClient::Pipe(s) => std::pin::Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            #[cfg(unix)]
            RawClient::Unix(s) => std::pin::Pin::new(s).poll_flush(cx),
            #[cfg(windows)]
            RawClient::Pipe(s) => std::pin::Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            #[cfg(unix)]
            RawClient::Unix(s) => std::pin::Pin::new(s).poll_shutdown(cx),
            #[cfg(windows)]
            RawClient::Pipe(s) => std::pin::Pin::new(s).poll_shutdown(cx),
        }
    }
}

fn test_endpoint(state: &PathBuf) -> PathBuf {
    #[cfg(unix)]
    {
        state.join("host.sock")
    }
    #[cfg(windows)]
    {
        PathBuf::from(format!(
            r"\\.\pipe\devforge-host-test-{}-{}",
            std::process::id(),
            state
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("state")
        ))
    }
}

fn other_drive_path() -> String {
    #[cfg(windows)]
    {
        let root = std::env::temp_dir();
        let drive = root
            .to_string_lossy()
            .chars()
            .next()
            .unwrap_or('C')
            .to_ascii_uppercase();
        let other = if drive == 'C' { 'D' } else { 'C' };
        format!(r"{other}:\Windows\System32\drivers\etc\hosts")
    }
    #[cfg(not(windows))]
    {
        "/etc/passwd".into()
    }
}

fn outside_secret_path() -> String {
    #[cfg(unix)]
    {
        "/etc/passwd".into()
    }
    #[cfg(windows)]
    {
        r"C:\Windows\System32\drivers\etc\hosts".into()
    }
}

fn workdir_command() -> String {
    #[cfg(unix)]
    {
        "pwd".into()
    }
    #[cfg(windows)]
    {
        "cd".into()
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "devforge-host-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    dir
}
