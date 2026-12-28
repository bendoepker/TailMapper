//! The window's calls to the service. Each one opens its own connection, so a
//! service restart needs no special handling.

use std::time::Duration;
use tailmapper_core::backend::BackendState;
use tailmapper_core::{Site, SiteId};
use tailmapper_ipc::{Client, IpcError, PROTOCOL_VERSION, Request, Response, ServiceStatus};

const REFRESH_TIMEOUT: Duration = Duration::from_secs(10);
/// The first connect also opens the TUN adapter, which can take a while.
const CHANGE_TIMEOUT: Duration = Duration::from_secs(30);

/// Everything the window shows, read in one go.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub status: ServiceStatus,
    /// `Err` when the service is fine but couldn't list sites.
    pub sites: Result<Vec<Site>, String>,
}

pub async fn snapshot() -> Result<Snapshot, String> {
    with_timeout(REFRESH_TIMEOUT, async {
        let mut client = connect().await?;
        let status = match send(&mut client, Request::Status).await? {
            Response::Status(s) => s,
            other => return Err(unexpected(other)),
        };
        if status.protocol != PROTOCOL_VERSION {
            return Err(format!(
                "The service speaks protocol {} and this app speaks {}. Update both to the same version.",
                status.protocol, PROTOCOL_VERSION
            ));
        }
        let sites = if status.backend_state == BackendState::Running {
            match send(&mut client, Request::ListSites).await {
                Ok(Response::Sites { sites }) => Ok(sites),
                Ok(other) => Err(unexpected(other)),
                Err(e) => Err(e),
            }
        } else {
            Ok(Vec::new())
        };
        Ok(Snapshot { status, sites })
    })
    .await
}

/// Connect or disconnect a site. Returns the sites now connected.
pub async fn set_connected(site: SiteId, on: bool) -> Result<Vec<SiteId>, String> {
    with_timeout(CHANGE_TIMEOUT, async {
        let mut client = connect().await?;
        let req = if on { Request::Connect { site } } else { Request::Disconnect { site } };
        match send(&mut client, req).await? {
            Response::Connected { connected } => Ok(connected),
            other => Err(unexpected(other)),
        }
    })
    .await
}

async fn connect() -> Result<Client, String> {
    Client::connect(&tailmapper_ipc::default_endpoint()).await.map_err(message)
}

async fn send(client: &mut Client, req: Request) -> Result<Response, String> {
    client.request(&req).await.map_err(message)
}

fn message(e: IpcError) -> String {
    e.to_string()
}

fn unexpected(res: Response) -> String {
    match res {
        Response::Error { message } => message,
        other => format!("Unexpected reply from the service: {other:?}"),
    }
}

async fn with_timeout<T>(limit: Duration, call: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::time::timeout(limit, call)
        .await
        .unwrap_or_else(|_| Err(format!("The service didn't answer within {} seconds.", limit.as_secs())))
}
