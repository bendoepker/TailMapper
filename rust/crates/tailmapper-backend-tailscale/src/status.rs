//! Parsing `/localapi/v0/status` into TailMapper sites.

use ipnet::{IpNet, Ipv4Net};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::net::IpAddr;
use tailmapper_core::backend::{BackendError, BackendState};
use tailmapper_core::{Mapping, Site, SiteId, SiteRoute, via6};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Status {
    backend_state: String,
    #[serde(rename = "AuthURL", default)]
    auth_url: String,
    #[serde(default)]
    peer: Option<BTreeMap<String, Peer>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Peer {
    #[serde(rename = "ID")]
    id: String,
    host_name: String,
    #[serde(default)]
    online: bool,
    #[serde(rename = "TailscaleIPs", default)]
    tailscale_ips: Vec<IpAddr>,
    /// Routes this peer is currently the primary router for.
    #[serde(default)]
    primary_routes: Option<Vec<IpNet>>,
}

pub fn parse(body: &[u8]) -> Result<Status, BackendError> {
    serde_json::from_slice(body).map_err(|e| BackendError::Protocol(format!("status JSON: {e}")))
}

impl Status {
    pub fn state(&self) -> BackendState {
        match self.backend_state.as_str() {
            "NoState" | "Starting" => BackendState::Starting,
            "NeedsLogin" => BackendState::NeedsLogin {
                auth_url: (!self.auth_url.is_empty()).then(|| self.auth_url.clone()),
            },
            "NeedsMachineAuth" => BackendState::NeedsApproval,
            "Stopped" => BackendState::Stopped,
            "Running" => BackendState::Running,
            other => BackendState::Unknown(other.to_string()),
        }
    }

    /// Group routes into sites. 4via6 routes are grouped by site ID, so two
    /// HA gateways at the same site show up as one site. Plain IPv4 routes
    /// (non-overlapping networks) become one site per gateway.
    pub fn sites(&self) -> Vec<Site> {
        let mut sites: BTreeMap<SiteId, Site> = BTreeMap::new();
        for peer in self.peer.iter().flat_map(|m| m.values()) {
            let gateway_addr = peer.tailscale_ips.first().copied();
            for net in peer.primary_routes.iter().flatten() {
                let (id, route) = match net {
                    IpNet::V6(v6) => match via6::route_from_via6(*v6) {
                        Some((site, real)) => (
                            SiteId(format!("via6:{site}")),
                            SiteRoute { real, mapping: Mapping::Via6 { site } },
                        ),
                        None => continue, // ordinary IPv6 route, not ours
                    },
                    IpNet::V4(v4) if !is_default(v4) => (
                        SiteId(format!("node:{}", peer.id)),
                        // Routed directly: overlay address == real address.
                        SiteRoute { real: *v4, mapping: Mapping::Ipv4Prefix { overlay: *v4 } },
                    ),
                    _ => continue, // exit-node default route
                };
                let site = sites.entry(id.clone()).or_insert_with(|| Site {
                    id,
                    name: peer.host_name.clone(),
                    online: false,
                    gateway_addr,
                    routes: Vec::new(),
                });
                site.online |= peer.online;
                if !site.routes.contains(&route) {
                    site.routes.push(route);
                }
            }
        }
        sites.into_values().collect()
    }
}

fn is_default(net: &Ipv4Net) -> bool {
    net.prefix_len() == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"{
        "BackendState": "Running",
        "AuthURL": "",
        "Peer": {
            "nodekey:aaa": {
                "ID": "n1", "HostName": "line3-gw", "Online": true,
                "TailscaleIPs": ["100.64.0.5", "fd7a:115c:a1e0::5"],
                "PrimaryRoutes": ["fd7a:115c:a1e0:b1a:0:7:a00:0/120"]
            },
            "nodekey:bbb": {
                "ID": "n2", "HostName": "line4-gw", "Online": false,
                "TailscaleIPs": ["100.64.0.6"],
                "PrimaryRoutes": ["fd7a:115c:a1e0:b1a:0:8:a00:0/120", "0.0.0.0/0"]
            },
            "nodekey:ccc": {
                "ID": "n3", "HostName": "office-gw", "Online": true,
                "TailscaleIPs": ["100.64.0.7"],
                "PrimaryRoutes": ["192.168.50.0/24"]
            },
            "nodekey:ddd": {
                "ID": "n4", "HostName": "laptop", "Online": true,
                "TailscaleIPs": ["100.64.0.8"], "PrimaryRoutes": null
            }
        }
    }"#;

    #[test]
    fn groups_sites() {
        let s = parse(FIXTURE.as_bytes()).unwrap();
        assert_eq!(s.state(), BackendState::Running);
        let sites = s.sites();
        assert_eq!(sites.len(), 3);

        let line3 = sites.iter().find(|s| s.id.0 == "via6:7").unwrap();
        assert_eq!(line3.name, "line3-gw");
        assert!(line3.online);
        assert_eq!(line3.routes[0].real, "10.0.0.0/24".parse::<Ipv4Net>().unwrap());
        assert_eq!(line3.routes[0].mapping, Mapping::Via6 { site: 7 });

        let line4 = sites.iter().find(|s| s.id.0 == "via6:8").unwrap();
        assert!(!line4.online);
        assert_eq!(line4.routes.len(), 1, "exit-node default route is ignored");

        assert!(sites.iter().any(|s| s.id.0 == "node:n3"));
    }

    #[test]
    fn needs_login() {
        let s = parse(br#"{"BackendState":"NeedsLogin","AuthURL":"https://login.example/a"}"#).unwrap();
        assert_eq!(
            s.state(),
            BackendState::NeedsLogin { auth_url: Some("https://login.example/a".into()) }
        );
        assert!(s.sites().is_empty());
    }
}
