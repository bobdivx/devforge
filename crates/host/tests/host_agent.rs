use devforge_host::{serve_with_shutdown, write_config, HostConfig, HostOp};
use std::path::PathBuf;
use std::time::Duration;

// call_at is in client module but not re-exported. Use the public client via a local copy? 
// The integration test talks HTTP itself if call_at stays private.

#[tokio::test]
async fn rejects_missing_token_and_honors_jail() {
    let root = temp_dir("root");
    let state = temp_dir("state");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    let token_file = state.join("token");
    std::fs::write(&token_file, "0123456789abcdef0123456789abcdef\n").unwrap();
    let socket = state.join("host.sock");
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

    wait_for_socket(&socket).await;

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
            path: "/etc/passwd".into(),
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
            command: "pwd".into(),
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

async fn wait_for_socket(socket: &PathBuf) {
    for _ in 0..50 {
        if socket.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("socket absent : {}", socket.display());
}

async fn raw_call(socket: &PathBuf, token: Option<&str>, body: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::UnixStream::connect(socket).await.unwrap();
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let req = format!(
        "POST /v1/op HTTP/1.1\r\nHost: localhost\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    String::from_utf8_lossy(&raw).into_owned()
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
