//! Keeps OS routes for mapped real subnets pointed at the TUN adapter.

use crate::NetError;
use ipnet::Ipv4Net;
use route_manager::{Route, RouteManager};
use std::net::IpAddr;

pub struct RouteSync {
    manager: RouteManager,
    if_index: u32,
    installed: Vec<Ipv4Net>,
}

impl RouteSync {
    pub fn new(if_index: u32) -> Result<Self, NetError> {
        Ok(Self { manager: RouteManager::new().map_err(NetError::Route)?, if_index, installed: Vec::new() })
    }

    fn route(&self, net: &Ipv4Net) -> Route {
        Route::new(IpAddr::V4(net.network()), net.prefix_len()).with_if_index(self.if_index)
    }

    pub fn add(&mut self, nets: &[Ipv4Net]) -> Result<(), NetError> {
        for net in nets {
            if self.installed.contains(net) {
                continue;
            }
            self.manager.add(&self.route(net)).map_err(NetError::Route)?;
            self.installed.push(*net);
            tracing::info!("route {net} -> TUN (if {})", self.if_index);
        }
        Ok(())
    }

    pub fn remove(&mut self, nets: &[Ipv4Net]) {
        for net in nets {
            if let Some(pos) = self.installed.iter().position(|n| n == net) {
                if let Err(e) = self.manager.delete(&self.route(net)) {
                    tracing::warn!("failed to remove route {net}: {e}");
                }
                self.installed.remove(pos);
            }
        }
    }
}

impl Drop for RouteSync {
    fn drop(&mut self) {
        let all = self.installed.clone();
        self.remove(&all);
    }
}
