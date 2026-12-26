use crate::{IpcError, Request, Response};
use async_trait::async_trait;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

/// Upper bound for one message, so a misbehaving local client can't make
/// the service buffer unbounded data.
const MAX_LINE: usize = 1 << 20;

/// `TAILMAPPER_PIPE` overrides the endpoint (tests, development).
pub fn default_endpoint() -> String {
    if let Ok(p) = std::env::var("TAILMAPPER_PIPE") {
        return p;
    }
    if cfg!(windows) { r"\\.\pipe\TailMapper".into() } else { "/run/tailmapper.sock".into() }
}

#[async_trait]
pub trait Handler: Send + Sync + 'static {
    async fn handle(&self, req: Request) -> Response;
}

// ---------------------------------------------------------------- server

/// Accept clients forever, one task per connection.
pub async fn serve(endpoint: &str, handler: Arc<dyn Handler>) -> Result<(), IpcError> {
    platform::serve(endpoint, handler).await
}

async fn handle_conn<S>(stream: S, handler: Arc<dyn Handler>)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (rd, mut wr) = tokio::io::split(stream);
    let mut rd = BufReader::new(rd);
    let mut line = String::new();
    loop {
        line.clear();
        let res = match read_line(&mut rd, &mut line).await {
            Ok(()) => match serde_json::from_str::<Request>(&line) {
                Ok(req) => handler.handle(req).await,
                Err(e) => Response::Error { message: format!("bad request: {e}") },
            },
            Err(IpcError::Closed) => return,
            Err(e) => {
                tracing::debug!("IPC client dropped: {e}");
                return;
            }
        };
        if write_msg(&mut wr, &res).await.is_err() {
            return;
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    /// SYSTEM and Administrators: full control. Interactive (logged-on)
    /// users: read/write, so the unprivileged app can connect. The owner
    /// keeps access so a console run during development works.
    const SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)(A;;GA;;;OW)";

    pub async fn serve(endpoint: &str, handler: Arc<dyn Handler>) -> Result<(), IpcError> {
        // first_pipe_instance: fail if another process already owns this
        // name, rather than sharing it with an impostor.
        let mut server = create(endpoint, true)?;
        tracing::info!("IPC listening on {endpoint}");
        loop {
            server.connect().await?;
            let conn = server;
            server = create(endpoint, false)?;
            tokio::spawn(handle_conn(conn, handler.clone()));
        }
    }

    fn create(endpoint: &str, first: bool) -> std::io::Result<NamedPipeServer> {
        let sd = SecurityDescriptor::from_sddl(SDDL)?;
        let mut attrs = windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<windows_sys::Win32::Security::SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: 0,
        };
        let mut opts = ServerOptions::new();
        opts.first_pipe_instance(first).reject_remote_clients(true);
        // SAFETY: attrs and the descriptor it points to outlive the call.
        unsafe { opts.create_with_security_attributes_raw(endpoint, (&raw mut attrs).cast()) }
    }

    struct SecurityDescriptor(*mut core::ffi::c_void);

    impl SecurityDescriptor {
        fn from_sddl(sddl: &str) -> std::io::Result<Self> {
            use windows_sys::Win32::Security::Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            };
            let wide: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
            let mut sd = std::ptr::null_mut();
            // SAFETY: `wide` is NUL-terminated; `sd` receives a LocalAlloc'd pointer.
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide.as_ptr(),
                    SDDL_REVISION_1,
                    &mut sd,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(Self(sd)) }
        }
    }

    impl Drop for SecurityDescriptor {
        fn drop(&mut self) {
            // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
            unsafe { windows_sys::Win32::Foundation::LocalFree(self.0) };
        }
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use tokio::net::UnixListener;

    pub async fn serve(endpoint: &str, handler: Arc<dyn Handler>) -> Result<(), IpcError> {
        let _ = std::fs::remove_file(endpoint);
        let listener = UnixListener::bind(endpoint)?;
        tracing::info!("IPC listening on {endpoint}");
        loop {
            let (conn, _) = listener.accept().await?;
            tokio::spawn(handle_conn(conn, handler.clone()));
        }
    }
}

// ---------------------------------------------------------------- client

/// A connection to the service. Requests are answered in order.
pub struct Client {
    rd: BufReader<tokio::io::ReadHalf<Box<dyn Stream>>>,
    wr: tokio::io::WriteHalf<Box<dyn Stream>>,
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

impl Client {
    pub async fn connect(endpoint: &str) -> Result<Self, IpcError> {
        let stream = open(endpoint).await.map_err(|cause| IpcError::Connect { endpoint: endpoint.into(), cause })?;
        let (rd, wr) = tokio::io::split(stream);
        Ok(Self { rd: BufReader::new(rd), wr })
    }

    pub async fn request(&mut self, req: &Request) -> Result<Response, IpcError> {
        write_msg(&mut self.wr, req).await?;
        let mut line = String::new();
        read_line(&mut self.rd, &mut line).await?;
        Ok(serde_json::from_str(&line)?)
    }
}

#[cfg(windows)]
async fn open(endpoint: &str) -> std::io::Result<Box<dyn Stream>> {
    use tokio::net::windows::named_pipe::ClientOptions;
    const ERROR_PIPE_BUSY: i32 = 231;
    for _ in 0..20 {
        match ClientOptions::new().open(endpoint) {
            Ok(p) => return Ok(Box::new(p)),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "pipe stayed busy"))
}

#[cfg(unix)]
async fn open(endpoint: &str) -> std::io::Result<Box<dyn Stream>> {
    Ok(Box::new(tokio::net::UnixStream::connect(endpoint).await?))
}

// ---------------------------------------------------------------- framing

async fn read_line<R: AsyncBufReadExt + Unpin>(rd: &mut R, line: &mut String) -> Result<(), IpcError> {
    use tokio::io::AsyncReadExt;
    let n = rd.take(MAX_LINE as u64 + 1).read_line(line).await?;
    if n == 0 {
        return Err(IpcError::Closed);
    }
    if !line.ends_with('\n') {
        return Err(if n > MAX_LINE { IpcError::TooLarge } else { IpcError::Closed });
    }
    Ok(())
}

async fn write_msg<W: AsyncWrite + Unpin, T: serde::Serialize>(wr: &mut W, msg: &T) -> Result<(), IpcError> {
    let mut buf = serde_json::to_vec(msg)?;
    buf.push(b'\n');
    wr.write_all(&buf).await?;
    wr.flush().await?;
    Ok(())
}
