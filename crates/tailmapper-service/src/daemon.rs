//! The service's state and the IPC handler.
//!
//! Only this process talks to the backend and changes the network. The TUN
//! adapter is opened on the first connect and kept until the service stops.

use async_trait::async_trait;
use std::collections::BTreeSet;
use std::sync::{Arc, RwLock};
use tailmapper_core::SiteId;
use tailmapper_core::backend::Backend;
use tailmapper_core::mapper::MappingTable;
use tailmapper_ipc::{Handler, PROTOCOL_VERSION, Request, Response, ServiceStatus};
use tailmapper_net::{RouteSync, SharedTable, TunConfig, open_tun, run_proxy};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

pub struct Daemon {
    backend: Box<dyn Backend>,
    table: SharedTable,
    net: Mutex<Option<Net>>,
}

struct Net {
    routes: RouteSync,
    proxy: JoinHandle<()>,
}

impl Drop for Net {
    fn drop(&mut self) {
        self.proxy.abort();
        // RouteSync's own Drop removes every installed route.
    }
}

impl Daemon {
    pub fn new(backend: Box<dyn Backend>) -> Self {
        Self { backend, table: Arc::new(RwLock::new(MappingTable::default())), net: Mutex::new(None) }
    }

    /// Remove all routes and close the proxy. Called on service stop.
    pub async fn shutdown(&self) {
        *self.net.lock().await = None;
    }

    fn connected(&self) -> Vec<SiteId> {
        let t = self.table.read().unwrap();
        t.routes().iter().map(|r| r.site.clone()).collect::<BTreeSet<_>>().into_iter().collect()
    }

    async fn status(&self) -> Response {
        let backend_state = match self.backend.state().await {
            Ok(s) => s,
            Err(e) => return error(e),
        };
        Response::Status(ServiceStatus {
            protocol: PROTOCOL_VERSION,
            service_version: env!("CARGO_PKG_VERSION").into(),
            backend: self.backend.name().into(),
            backend_state,
            connected: self.connected(),
        })
    }

    async fn connect(&self, id: SiteId) -> Result<Response, String> {
        let site = self
            .backend
            .sites()
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(|| format!("site {id} not found"))?;
        if !site.online {
            return Err(format!("site {} ({id}) is offline", site.name));
        }

        // Hold the net lock for the whole change so two clients can't race.
        let mut net = self.net.lock().await;
        let nets = self.table.write().unwrap().connect(&site).map_err(|e| e.to_string())?;

        let result = async {
            if net.is_none() {
                *net = Some(self.open_net()?);
            }
            net.as_mut().unwrap().routes.add(&nets).map_err(|e| e.to_string())
        }
        .await;
        if let Err(e) = result {
            /* TODO: ensure all routes already on the tun device are disconnected as well */
            self.table.write().unwrap().disconnect(&id);
            return Err(e);
        }
        tracing::info!("connected {} ({id}): {nets:?}", site.name);
        Ok(Response::Connected { connected: self.connected() })
    }

    async fn disconnect(&self, id: SiteId) -> Response {
        let mut net = self.net.lock().await;
        let nets = self.table.write().unwrap().disconnect(&id);
        if let Some(n) = net.as_mut() {
            n.routes.remove(&nets);
        }
        if !nets.is_empty() {
            tracing::info!("disconnected {id}: {nets:?}");
        }
        Response::Connected { connected: self.connected() }
    }

    fn open_net(&self) -> Result<Net, String> {
        let tun = open_tun(&TunConfig::default()).map_err(|e| format!("{e} (is wintun.dll next to the service exe?)"))?;
        let routes = RouteSync::new(tun.if_index).map_err(|e| e.to_string())?;
        let table = self.table.clone();
        let proxy = tokio::spawn(async move {
            if let Err(e) = run_proxy(tun.io, tun.mtu, table).await {
                tracing::error!("proxy stopped: {e}");
            }
        });
        Ok(Net { routes, proxy })
    }
}

fn error(e: impl std::fmt::Display) -> Response {
    Response::Error { message: e.to_string() }
}

#[async_trait]
impl Handler for Daemon {
    async fn handle(&self, req: Request) -> Response {
        tracing::debug!("request: {req:?}");
        match req {
            Request::Status => self.status().await,
            Request::ListSites => match self.backend.sites().await {
                Ok(sites) => Response::Sites { sites },
                Err(e) => error(e),
            },
            Request::Connect { site } => self.connect(site).await.unwrap_or_else(error),
            Request::Disconnect { site } => self.disconnect(site).await,
        }
    }
}
