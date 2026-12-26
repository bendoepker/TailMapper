use serde::{Deserialize, Serialize};
use tailmapper_core::backend::BackendState;
use tailmapper_core::{Site, SiteId};

/// Bump when a message changes incompatibly. The app checks it via `Status`.
pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// Service, backend and connection state.
    Status,
    /// Sites from the backend, fetched fresh by the service.
    ListSites,
    /// Route this site's real subnets through TailMapper.
    Connect { site: SiteId },
    /// Remove this site's routes.
    Disconnect { site: SiteId },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Status(ServiceStatus),
    Sites { sites: Vec<Site> },
    /// Connect/Disconnect succeeded; the sites now connected.
    Connected { connected: Vec<SiteId> },
    Error { message: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub protocol: u32,
    pub service_version: String,
    pub backend: String,
    pub backend_state: BackendState,
    pub connected: Vec<SiteId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format_is_stable() {
        let req = Request::Connect { site: SiteId("via6:7".into()) };
        assert_eq!(serde_json::to_string(&req).unwrap(), r#"{"type":"connect","site":"via6:7"}"#);

        let res = Response::Status(ServiceStatus {
            protocol: PROTOCOL_VERSION,
            service_version: "0.1.0".into(),
            backend: "tailscale".into(),
            backend_state: BackendState::Unavailable("no daemon".into()),
            connected: vec![],
        });
        let json = serde_json::to_string(&res).unwrap();
        assert!(json.contains(r#""backend_state":{"state":"unavailable","detail":"no daemon"}"#), "{json}");
        assert_eq!(serde_json::from_str::<Response>(&json).unwrap(), res);
    }
}
