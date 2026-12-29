//! Tailscale 4via6 address math.
//!
//! Layout (128 bits): `fd7a:115c:a1e0:0b1a` (64-bit prefix), 32-bit site ID
//! (Tailscale only allows 0..=65535), then the 32-bit IPv4 address.
//! Example: `tailscale debug via 7 10.1.1.0/24` -> `fd7a:115c:a1e0:b1a:0:7:a01:100/120`.

use ipnet::{Ipv4Net, Ipv6Net};
use std::net::{Ipv4Addr, Ipv6Addr};

const PREFIX: [u16; 4] = [0xfd7a, 0x115c, 0xa1e0, 0x0b1a];

/// Build the 4via6 address for `ip` at `site`.
pub fn to_via6(site: u16, ip: Ipv4Addr) -> Ipv6Addr {
    let [a, b, c, d] = ip.octets();
    Ipv6Addr::new(
        PREFIX[0],
        PREFIX[1],
        PREFIX[2],
        PREFIX[3],
        0,
        site,
        u16::from_be_bytes([a, b]),
        u16::from_be_bytes([c, d]),
    )
}

/// Split a 4via6 address into (site, IPv4). Returns `None` when the address
/// isn't in the 4via6 range or the site ID doesn't fit in 16 bits.
pub fn from_via6(addr: Ipv6Addr) -> Option<(u16, Ipv4Addr)> {
    let s = addr.segments();
    if s[..4] != PREFIX || s[4] != 0 {
        return None;
    }
    let [a, b] = s[6].to_be_bytes();
    let [c, d] = s[7].to_be_bytes();
    Some((s[5], Ipv4Addr::new(a, b, c, d)))
}

/// Convert an advertised 4via6 route (e.g. `.../120`) into (site, real IPv4 subnet).
pub fn route_from_via6(net: Ipv6Net) -> Option<(u16, Ipv4Net)> {
    let plen = net.prefix_len().checked_sub(96)?;
    let (site, ip) = from_via6(net.network())?;
    Some((site, Ipv4Net::new(ip, plen).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_tailscale_debug_via_example() {
        let addr = to_via6(7, Ipv4Addr::new(10, 1, 1, 0));
        assert_eq!(addr, "fd7a:115c:a1e0:b1a:0:7:a01:100".parse::<Ipv6Addr>().unwrap());
    }

    #[test]
    fn round_trip() {
        let ip = Ipv4Addr::new(192, 168, 1, 20);
        assert_eq!(from_via6(to_via6(65535, ip)), Some((65535, ip)));
    }

    #[test]
    fn rejects_non_via6() {
        assert_eq!(from_via6("fd7a:115c:a1e0::1".parse().unwrap()), None);
        // Site IDs above 16 bits are invalid for Tailscale.
        assert_eq!(from_via6("fd7a:115c:a1e0:b1a:1:7:a01:100".parse().unwrap()), None);
    }

    #[test]
    fn route_conversion() {
        let net: Ipv6Net = "fd7a:115c:a1e0:b1a:0:7:a01:100/120".parse().unwrap();
        assert_eq!(route_from_via6(net), Some((7, "10.1.1.0/24".parse().unwrap())));
        let too_short: Ipv6Net = "fd7a:115c:a1e0:b1a::/64".parse().unwrap();
        assert_eq!(route_from_via6(too_short), None);
    }
}
