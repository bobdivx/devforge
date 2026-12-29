//! Canal local de l'agent hôte.
//!
//! Unix : socket de domaine, permissions 0660.
//! Windows : named pipe `\\.\pipe\…`, clients distants refusés, DACL
//! limitée au compte courant. Aucune écoute TCP.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

#[cfg(unix)]
pub type RawStream = tokio::net::UnixStream;

#[cfg(windows)]
pub enum RawStream {
    Client(tokio::net::windows::named_pipe::NamedPipeClient),
    Server(tokio::net::windows::named_pipe::NamedPipeServer),
}

pub struct IpcStream {
    inner: RawStream,
}

impl IpcStream {
    fn new(inner: RawStream) -> Self {
        Self { inner }
    }
}

impl AsyncRead for IpcStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        #[cfg(unix)]
        {
            Pin::new(&mut self.inner).poll_read(cx, buf)
        }
        #[cfg(windows)]
        {
            match &mut self.inner {
                RawStream::Client(s) => Pin::new(s).poll_read(cx, buf),
                RawStream::Server(s) => Pin::new(s).poll_read(cx, buf),
            }
        }
    }
}

impl AsyncWrite for IpcStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        #[cfg(unix)]
        {
            Pin::new(&mut self.inner).poll_write(cx, buf)
        }
        #[cfg(windows)]
        {
            match &mut self.inner {
                RawStream::Client(s) => Pin::new(s).poll_write(cx, buf),
                RawStream::Server(s) => Pin::new(s).poll_write(cx, buf),
            }
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        #[cfg(unix)]
        {
            Pin::new(&mut self.inner).poll_flush(cx)
        }
        #[cfg(windows)]
        {
            match &mut self.inner {
                RawStream::Client(s) => Pin::new(s).poll_flush(cx),
                RawStream::Server(s) => Pin::new(s).poll_flush(cx),
            }
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        #[cfg(unix)]
        {
            Pin::new(&mut self.inner).poll_shutdown(cx)
        }
        #[cfg(windows)]
        {
            match &mut self.inner {
                RawStream::Client(s) => Pin::new(s).poll_shutdown(cx),
                RawStream::Server(s) => Pin::new(s).poll_shutdown(cx),
            }
        }
    }
}

pub async fn connect(endpoint: &Path) -> Result<IpcStream, String> {
    #[cfg(unix)]
    {
        let stream = tokio::net::UnixStream::connect(endpoint)
            .await
            .map_err(|e| format!("Connexion à l'agent hôte impossible : {e}"))?;
        Ok(IpcStream::new(stream))
    }
    #[cfg(windows)]
    {
        let name = pipe_name(endpoint)?;
        let client = open_pipe_client(&name).await?;
        {
            use std::os::windows::io::AsRawHandle;
            crate::winsec::ensure_pipe_server_is_current_user(client.as_raw_handle() as _)?;
        }
        Ok(IpcStream::new(RawStream::Client(client)))
    }
}

pub fn endpoint_available(endpoint: &Path) -> bool {
    #[cfg(unix)]
    {
        endpoint.exists()
    }
    #[cfg(windows)]
    {
        pipe_name(endpoint)
            .ok()
            .map(|name| named_pipe_present(&name))
            .unwrap_or(false)
    }
}

/// Vérifie la présence du pipe sans s'y connecter : une ouverture client
/// consommerait une instance et pourrait bloquer le vrai appel.
#[cfg(windows)]
fn named_pipe_present(name: &str) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = std::ffi::OsStr::new(name)
        .encode_wide()
        .chain(Some(0))
        .collect();
    unsafe { windows_sys::Win32::System::Pipes::WaitNamedPipeW(wide.as_ptr(), 200) != 0 }
}

pub struct IpcListener {
    endpoint: PathBuf,
    #[cfg(unix)]
    inner: tokio::net::UnixListener,
    #[cfg(windows)]
    next: tokio::net::windows::named_pipe::NamedPipeServer,
}

impl IpcListener {
    pub fn bind(endpoint: &Path) -> Result<Self, String> {
        #[cfg(unix)]
        {
            if let Some(parent) = endpoint.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            if endpoint.exists() {
                std::fs::remove_file(endpoint).map_err(|e| e.to_string())?;
            }
            let inner = tokio::net::UnixListener::bind(endpoint).map_err(|e| {
                format!("Impossible d'écouter sur {} : {e}", endpoint.display())
            })?;
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::Permissions::from_mode(0o660);
            std::fs::set_permissions(endpoint, mode).map_err(|e| e.to_string())?;
            Ok(Self {
                endpoint: endpoint.to_path_buf(),
                inner,
            })
        }
        #[cfg(windows)]
        {
            let name = pipe_name(endpoint)?;
            let next = create_pipe_instance(&name, true)?;
            Ok(Self {
                endpoint: PathBuf::from(name),
                next,
            })
        }
    }

    pub fn endpoint(&self) -> &Path {
        &self.endpoint
    }

}

impl axum::serve::Listener for IpcListener {
    type Io = IpcStream;
    type Addr = EndpointAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        #[cfg(unix)]
        {
            loop {
                match self.inner.accept().await {
                    Ok((stream, _)) => {
                        return (
                            IpcStream::new(stream),
                            EndpointAddr(self.endpoint.clone()),
                        );
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "accept socket hôte");
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    }
                }
            }
        }
        #[cfg(windows)]
        {
            loop {
                if let Err(err) = self.next.connect().await {
                    tracing::warn!(error = %err, "accept named pipe hôte");
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    continue;
                }
                let name = self.endpoint.to_string_lossy().into_owned();
                let replacement = loop {
                    match create_pipe_instance(&name, false) {
                        Ok(server) => break server,
                        Err(err) => {
                            tracing::warn!(error = %err, "instance named pipe suivante");
                            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        }
                    }
                };
                let connected = std::mem::replace(&mut self.next, replacement);
                return (
                    IpcStream::new(RawStream::Server(connected)),
                    EndpointAddr(self.endpoint.clone()),
                );
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(EndpointAddr(self.endpoint.clone()))
    }
}

#[derive(Clone, Debug)]
pub struct EndpointAddr(PathBuf);

impl std::fmt::Display for EndpointAddr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.display())
    }
}

#[cfg(windows)]
pub fn pipe_name(endpoint: &Path) -> Result<String, String> {
    let raw = endpoint.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Nom de named pipe vide.".into());
    }
    let normalized = trimmed.replace('/', "\\");
    let lower = normalized.to_ascii_lowercase();
    if lower.starts_with(r"\\.\pipe\") {
        let rest = &normalized[r"\\.\pipe\".len()..];
        if rest.is_empty() || rest.contains('\\') || rest.contains("..") {
            return Err(format!("Nom de named pipe invalide : {trimmed}"));
        }
        return Ok(format!(r"\\.\pipe\{rest}"));
    }
    if normalized.contains('\\') || normalized.contains("..") {
        return Err(format!(
            "Le canal Windows doit être un named pipe local (\\\\.\\pipe\\nom) : {trimmed}"
        ));
    }
    Ok(format!(r"\\.\pipe\{normalized}"))
}

#[cfg(windows)]
fn create_pipe_instance(
    name: &str,
    first: bool,
) -> Result<tokio::net::windows::named_pipe::NamedPipeServer, String> {
    use crate::winsec;
    let sd = winsec::owner_only_sd()?;
    let mut attrs = sd.attributes();
    let mut opts = tokio::net::windows::named_pipe::ServerOptions::new();
    opts.reject_remote_clients(true);
    if first {
        opts.first_pipe_instance(true);
    }
    unsafe {
        opts.create_with_security_attributes_raw(name, (&mut attrs as *mut _) as *mut _)
            .map_err(|e| format!("Impossible d'écouter sur {name} : {e}"))
    }
}

#[cfg(windows)]
async fn open_pipe_client(
    name: &str,
) -> Result<tokio::net::windows::named_pipe::NamedPipeClient, String> {
    use tokio::net::windows::named_pipe::ClientOptions;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        match ClientOptions::new().open(name) {
            Ok(client) => return Ok(client),
            Err(err) if err.raw_os_error() == Some(231) => {
                if std::time::Instant::now() >= deadline {
                    return Err(format!("Named pipe occupé ({name}) : {err}"));
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            Err(err) => {
                return Err(format!("Connexion à l'agent hôte impossible : {err}"));
            }
        }
    }
}
