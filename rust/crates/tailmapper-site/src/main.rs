//! TailMapper site agent for the remote gateway (Raspberry Pi / mini PC).
//!
//! Planned: detect the machine LAN, advertise it (4via6 for Tailscale and
//! Headscale, nftables NETMAP for other overlays), site naming, an optional
//! GPIO key switch to allow/deny remote access, and a local connection log.
//!
//! Today it only prints the route to advertise for a site.

use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use ipnet::Ipv4Net;
use tailmapper_core::via6;

#[derive(Parser)]
#[command(version, about = "TailMapper site agent")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Print the 4via6 route and the `tailscale set` command for a site.
    Via {
        /// Site ID, unique per site in your tailnet (0-65535).
        site: u16,
        /// The machine network, e.g. 10.0.0.0/24.
        subnet: Ipv4Net,
    },
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Via { site, subnet } => {
            ensure!(subnet == subnet.trunc(), "{subnet} has host bits set; use {}", subnet.trunc());
            let route = format!("{}/{}", via6::to_via6(site, subnet.network()), subnet.prefix_len() + 96);
            println!("{route}");
            println!("tailscale set --advertise-routes={route}");
        }
    }
    Ok(())
}
