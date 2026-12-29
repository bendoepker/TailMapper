//! TUN device + user-space TCP/IP proxy.
//!
//! Windows routes each mapped real subnet (e.g. 10.0.0.0/24) to the TUN
//! adapter. `ipstack` terminates the TCP/UDP flows in user space, and each
//! flow is re-opened as a normal OS socket to the overlay address (4via6 or
//! mapped IPv4), which the OS then sends through the backend's own adapter.
//! Pings are relayed the same way, by pinging the overlay address.
//! No IP forwarding, no packet rewriting, no kernel driver of our own.

mod device;
mod icmp;
mod proxy;
mod routes;

pub use device::{TunConfig, TunHandle, open_tun};
pub use proxy::run_proxy;
pub use routes::RouteSync;

use std::sync::{Arc, RwLock};
use tailmapper_core::mapper::MappingTable;

/// Mapping table shared between the control side (connect/disconnect) and
/// the proxy (per-flow lookups).
pub type SharedTable = Arc<RwLock<MappingTable>>;

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("TUN device: {0}")]
    Tun(std::io::Error),
    #[error("route table: {0}")]
    Route(std::io::Error),
    #[error("ipstack: {0}")]
    Stack(#[from] ipstack::IpStackError),
}
