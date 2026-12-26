//! Minimal HTTP/1.1 client for the tailscaled LocalAPI.

use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::Request;
use hyper_util::rt::TokioIo;
use tailmapper_core::backend::BackendError;
use tokio::io::{AsyncRead, AsyncWrite};

/// The LocalAPI ignores the host, but HTTP/1.1 requires one; this is what
/// the official client sends.
const HOST: &str = "local-tailscaled.sock";

#[cfg(windows)]
pub const DEFAULT_ENDPOINT: &str = r"\\.\pipe\ProtectedPrefix\Administrators\Tailscale\tailscaled";
#[cfg(not(windows))]
pub const DEFAULT_ENDPOINT: &str = "/var/run/tailscale/tailscaled.sock";

#[derive(Debug, Clone)]
pub struct LocalApi {
    endpoint: String,
}

impl Default for LocalApi {
    fn default() -> Self {
        Self { endpoint: DEFAULT_ENDPOINT.to_string() }
    }
}

impl LocalApi {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self { endpoint: endpoint.into() }
    }

    /// GET a LocalAPI path and return the body. A fresh connection per call
    /// keeps this simple; status calls are infrequent.
    pub async fn get(&self, path: &str) -> Result<Bytes, BackendError> {
        let io = self.connect().await?;
        request(io, path).await
    }

    #[cfg(windows)]
    async fn connect(&self) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + 'static, BackendError> {
        use std::time::Duration;
        use tokio::net::windows::named_pipe::ClientOptions;
        const ERROR_PIPE_BUSY: i32 = 231;

        // All pipe instances can be briefly busy; retry a few times.
        for _ in 0..10 {
            match ClientOptions::new().open(&self.endpoint) {
                Ok(pipe) => return Ok(pipe),
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(e) => return Err(unreachable(&self.endpoint, e)),
            }
        }
        Err(BackendError::Unreachable(format!("{} stayed busy", self.endpoint)))
    }

    #[cfg(not(windows))]
    async fn connect(&self) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + 'static, BackendError> {
        tokio::net::UnixStream::connect(&self.endpoint)
            .await
            .map_err(|e| unreachable(&self.endpoint, e))
    }
}

fn unreachable(endpoint: &str, e: std::io::Error) -> BackendError {
    BackendError::Unreachable(format!("{endpoint}: {e} (is the Tailscale service running?)"))
}

async fn request<I>(io: I, path: &str) -> Result<Bytes, BackendError>
where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let proto = |e: hyper::Error| BackendError::Protocol(e.to_string());
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(io)).await.map_err(proto)?;
    tokio::spawn(async move {
        if let Err(e) = conn.await {
            tracing::debug!("localapi connection closed: {e}");
        }
    });

    let req = Request::get(path)
        .header(hyper::header::HOST, HOST)
        .body(Empty::<Bytes>::new())
        .map_err(|e| BackendError::Protocol(e.to_string()))?;
    let res = sender.send_request(req).await.map_err(proto)?;
    let status = res.status();
    let body = res.into_body().collect().await.map_err(proto)?.to_bytes();
    if !status.is_success() {
        return Err(BackendError::Protocol(format!(
            "{path}: HTTP {status}: {}",
            String::from_utf8_lossy(&body).trim()
        )));
    }
    Ok(body)
}
