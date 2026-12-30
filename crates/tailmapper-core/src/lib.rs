//! Backend-agnostic types for TailMapper.
//!
//! The client only knows about [`Site`]s: a remote machine network with its
//! real (often overlapping) IPv4 subnets and a [`Mapping`] that says how to
//! reach those subnets over whatever overlay network is in use.

pub mod backend;
pub mod display;
pub mod mapper;
pub mod via6;

use ipnet::Ipv4Net;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

/// Stable identifier for a site, unique within one backend.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SiteId(pub String);

impl std::fmt::Display for SiteId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// How the real IPv4 addresses at a site are reached over the overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mapping {
    /// Tailscale/Headscale 4via6: `fd7a:115c:a1e0:b1a:0:<site>:<ipv4>`.
    Via6 { site: u16 },
    /// Generic overlays: the site gateway 1:1 maps the real subnet onto a
    /// unique overlay IPv4 subnet of the same size (e.g. nftables NETMAP).
    Ipv4Prefix { overlay: Ipv4Net },
}

/// One routed subnet at a site.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteRoute {
    /// The subnet as the engineer knows it (what's in the PLC project).
    pub real: Ipv4Net,
    pub mapping: Mapping,
}

/// A remote machine network exposed by a site gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    pub id: SiteId,
    /// Human-friendly name (gateway host name until site naming exists).
    pub name: String,
    pub online: bool,
    /// When an offline site was last reachable. `None` while online, or if
    /// the backend doesn't know.
    #[serde(default)]
    pub last_seen: Option<jiff::Timestamp>,
    /// The gateway's own overlay address, if the backend has one.
    pub gateway_addr: Option<IpAddr>,
    pub routes: Vec<SiteRoute>,
}

impl Site {
    /// Translate a real IPv4 destination into its overlay address, if this
    /// site has a route covering it.
    pub fn overlay_addr(&self, real: std::net::Ipv4Addr) -> Option<IpAddr> {
        self.routes
            .iter()
            .find(|r| r.real.contains(&real))
            .map(|r| mapper::translate(&r.real, &r.mapping, real))
    }
}
