//! The interface every overlay backend implements (Tailscale, Headscale via
//! the Tailscale client, and later NetBird, plain WireGuard, embedded, ...).

use crate::Site;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// Coarse backend state, enough for the UI to tell the user what to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum BackendState {
    /// Backend software isn't installed or its daemon isn't reachable.
    Unavailable(String),
    NeedsLogin { auth_url: Option<String> },
    /// Logged in but waiting on an admin to approve this device.
    NeedsApproval,
    Stopped,
    Starting,
    Running,
    /// Backend reported something we don't understand (e.g. a newer version).
    Unknown(String),
}

#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("backend not reachable: {0}")]
    Unreachable(String),
    #[error("backend protocol error: {0}")]
    Protocol(String),
    #[error("not supported by this backend")]
    Unsupported,
}

#[async_trait]
pub trait Backend: Send + Sync {
    /// Short name for logs and the UI, e.g. "tailscale".
    fn name(&self) -> &'static str;

    async fn state(&self) -> Result<BackendState, BackendError>;

    /// All sites this user can see. Empty when not running.
    async fn sites(&self) -> Result<Vec<Site>, BackendError>;

    /// Bring the overlay up (log in / connect). Optional.
    async fn start(&self) -> Result<(), BackendError> {
        Err(BackendError::Unsupported)
    }
}
