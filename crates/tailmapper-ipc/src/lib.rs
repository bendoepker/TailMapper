//! Local IPC between the unprivileged TailMapper app and the privileged
//! service.
//!
//! The service is the only process that talks to the backend (Tailscale,
//! Headscale, ...) or changes the network. The app asks it for state and
//! sites and tells it which sites to connect.
//!
//! Transport: a named pipe on Windows (`\\.\pipe\TailMapper`), a Unix socket
//! elsewhere. Framing: one JSON object per line, one response per request.

mod protocol;
mod transport;

pub use protocol::{PROTOCOL_VERSION, Request, Response, ServiceStatus};
pub use transport::{Client, Handler, default_endpoint, serve};

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("can't reach the TailMapper service at {endpoint}: {cause} (is the service installed and running?)")]
    Connect { endpoint: String, cause: std::io::Error },
    #[error("pipe I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("bad message: {0}")]
    Decode(#[from] serde_json::Error),
    #[error("the service closed the connection")]
    Closed,
    #[error("message too large")]
    TooLarge,
}
