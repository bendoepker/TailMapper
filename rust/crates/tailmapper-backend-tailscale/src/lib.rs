//! Tailscale backend: talks to the local `tailscaled` over its LocalAPI
//! (named pipe on Windows, Unix socket elsewhere). Works the same for
//! Tailscale's hosted control plane and self-hosted Headscale, because the
//! client and the LocalAPI are identical.
//!
//! Note: the LocalAPI isn't a stable public API. Pin tested client versions.

mod localapi;
mod status;

use async_trait::async_trait;
use tailmapper_core::Site;
use tailmapper_core::backend::{Backend, BackendError, BackendState};

pub use localapi::LocalApi;

pub struct TailscaleBackend {
    api: LocalApi,
}

impl TailscaleBackend {
    pub fn new() -> Self {
        Self { api: LocalApi::default() }
    }

    pub fn with_api(api: LocalApi) -> Self {
        Self { api }
    }

    async fn status(&self) -> Result<status::Status, BackendError> {
        let body = self.api.get("/localapi/v0/status").await?;
        status::parse(&body)
    }
}

impl Default for TailscaleBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Backend for TailscaleBackend {
    fn name(&self) -> &'static str {
        "tailscale"
    }

    async fn state(&self) -> Result<BackendState, BackendError> {
        match self.status().await {
            Ok(s) => Ok(s.state()),
            Err(BackendError::Unreachable(msg)) => Ok(BackendState::Unavailable(msg)),
            Err(e) => Err(e),
        }
    }

    async fn sites(&self) -> Result<Vec<Site>, BackendError> {
        let s = self.status().await?;
        if s.state() != BackendState::Running {
            return Ok(Vec::new());
        }
        Ok(s.sites())
    }
}
