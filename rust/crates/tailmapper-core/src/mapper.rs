//! Real-address -> overlay-address translation and the active mapping table.
//!
//! The user picks which site each real subnet should go to ("connect to
//! Line 3"). Overlapping subnets at different sites are fine: only one site
//! can own a given real subnet on this PC at a time, like eCatcher.

use crate::{Mapping, Site, SiteId};
use ipnet::Ipv4Net;
use std::net::{IpAddr, Ipv4Addr};

/// Translate `real` (inside `subnet`) using `mapping`.
pub fn translate(subnet: &Ipv4Net, mapping: &Mapping, real: Ipv4Addr) -> IpAddr {
    match *mapping {
        Mapping::Via6 { site } => IpAddr::V6(crate::via6::to_via6(site, real)),
        Mapping::Ipv4Prefix { overlay } => {
            let host_bits = u32::from(real) & !u32::from(subnet.netmask());
            IpAddr::V4(Ipv4Addr::from(u32::from(overlay.network()) | host_bits))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveRoute {
    pub site: SiteId,
    pub real: Ipv4Net,
    pub mapping: Mapping,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MapError {
    #[error("{real} is already mapped to site {site}")]
    Conflict { real: Ipv4Net, site: SiteId },
}

/// The set of real subnets currently routed into the TUN device.
#[derive(Debug, Default, Clone)]
pub struct MappingTable {
    routes: Vec<ActiveRoute>,
}

impl MappingTable {
    /// Map every route of `site`. Fails without changes if any real subnet
    /// overlaps one already mapped to a different site.
    pub fn connect(&mut self, site: &Site) -> Result<Vec<Ipv4Net>, MapError> {
        for r in &site.routes {
            if let Some(existing) = self
                .routes
                .iter()
                .find(|a| a.site != site.id && overlaps(&a.real, &r.real))
            {
                return Err(MapError::Conflict { real: r.real, site: existing.site.clone() });
            }
        }
        self.disconnect(&site.id);
        self.routes.extend(site.routes.iter().map(|r| ActiveRoute {
            site: site.id.clone(),
            real: r.real,
            mapping: r.mapping,
        }));
        Ok(site.routes.iter().map(|r| r.real).collect())
    }

    /// Remove a site's routes; returns the real subnets that were removed.
    pub fn disconnect(&mut self, site: &SiteId) -> Vec<Ipv4Net> {
        let (gone, keep) = std::mem::take(&mut self.routes).into_iter().partition(|a| &a.site == site);
        self.routes = keep;
        gone.into_iter().map(|a: ActiveRoute| a.real).collect()
    }

    /// Where should traffic for `real` go? Most specific match wins.
    pub fn resolve(&self, real: Ipv4Addr) -> Option<IpAddr> {
        self.routes
            .iter()
            .filter(|a| a.real.contains(&real))
            .max_by_key(|a| a.real.prefix_len())
            .map(|a| translate(&a.real, &a.mapping, real))
    }

    pub fn routes(&self) -> &[ActiveRoute] {
        &self.routes
    }
}

fn overlaps(a: &Ipv4Net, b: &Ipv4Net) -> bool {
    a.contains(&b.network()) || b.contains(&a.network())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SiteRoute;

    fn site(id: &str, real: &str, mapping: Mapping) -> Site {
        Site {
            id: SiteId(id.into()),
            name: id.into(),
            online: true,
            last_seen: None,
            gateway_addr: None,
            routes: vec![SiteRoute { real: real.parse().unwrap(), mapping }],
        }
    }

    #[test]
    fn ipv4_prefix_keeps_host_bits() {
        let out = translate(
            &"10.0.0.0/24".parse().unwrap(),
            &Mapping::Ipv4Prefix { overlay: "10.200.17.0/24".parse().unwrap() },
            Ipv4Addr::new(10, 0, 0, 42),
        );
        assert_eq!(out, IpAddr::V4(Ipv4Addr::new(10, 200, 17, 42)));
    }

    #[test]
    fn overlapping_sites_conflict() {
        let mut t = MappingTable::default();
        t.connect(&site("a", "10.0.0.0/24", Mapping::Via6 { site: 1 })).unwrap();
        let err = t.connect(&site("b", "10.0.0.0/24", Mapping::Via6 { site: 2 })).unwrap_err();
        assert_eq!(err, MapError::Conflict { real: "10.0.0.0/24".parse().unwrap(), site: SiteId("a".into()) });
    }

    #[test]
    fn switch_sites_after_disconnect() {
        let mut t = MappingTable::default();
        let a = site("a", "10.0.0.0/24", Mapping::Via6 { site: 1 });
        let b = site("b", "10.0.0.0/24", Mapping::Via6 { site: 2 });
        t.connect(&a).unwrap();
        t.disconnect(&a.id);
        t.connect(&b).unwrap();
        assert_eq!(
            t.resolve(Ipv4Addr::new(10, 0, 0, 1)),
            Some(IpAddr::V6(crate::via6::to_via6(2, Ipv4Addr::new(10, 0, 0, 1))))
        );
        assert_eq!(t.resolve(Ipv4Addr::new(10, 0, 1, 1)), None);
    }
}
