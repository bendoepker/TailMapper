//! The command line: `tmcli status`, `sites`, `connect` and `disconnect`.
//! Runs as a normal user and talks only to the service, like the app does.

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use tailmapper_core::display::local_time;
use tailmapper_core::{Mapping, SiteId};
use tailmapper_ipc::{Client, PROTOCOL_VERSION, Request, Response};

#[derive(Parser)]
#[command(name = "tmcli", version, about = "Connect to remote machine networks from the command line")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Service and backend state, and which sites are connected.
    Status,
    /// List the sites you can reach.
    Sites,
    /// Route a site's machine network to this PC.
    Connect { site: String },
    /// Stop routing a site's machine network.
    Disconnect { site: String },
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let cmd = Cli::parse().cmd;
    let mut client = Client::connect(&tailmapper_ipc::default_endpoint()).await?;

    match cmd {
        Cmd::Status => match client.request(&Request::Status).await? {
            Response::Status(s) => {
                if s.protocol != PROTOCOL_VERSION {
                    bail!("service speaks protocol {}, this app speaks {}; update both", s.protocol, PROTOCOL_VERSION);
                }
                println!("Service {} ({} backend)", s.service_version, s.backend);
                println!("Backend: {}", s.backend_state);
                if s.connected.is_empty() {
                    println!("No sites connected.");
                } else {
                    println!("Connected: {}", join(&s.connected));
                }
            }
            other => fail(other)?,
        },
        Cmd::Sites => match client.request(&Request::ListSites).await? {
            Response::Sites { sites } if sites.is_empty() => println!("No sites found."),
            Response::Sites { sites } => {
                for site in sites {
                    let status = if site.online { "online " } else { "offline" };
                    let seen = match site.last_seen {
                        Some(t) => format!("  (last seen {})", local_time(t)),
                        None => String::new(),
                    };
                    println!("{status}  {:<14} {}{seen}", site.id, site.name);
                    for r in &site.routes {
                        let via = match r.mapping {
                            Mapping::Via6 { site } => format!("4via6 site {site}"),
                            Mapping::Ipv4Prefix { overlay } if overlay == r.real => "direct".into(),
                            Mapping::Ipv4Prefix { overlay } => format!("as {overlay}"),
                        };
                        println!("           {:<18} {via}", r.real);
                    }
                }
            }
            other => fail(other)?,
        },
        Cmd::Connect { site } => match client.request(&Request::Connect { site: SiteId(site) }).await? {
            Response::Connected { connected } => println!("Connected: {}", join(&connected)),
            other => fail(other)?,
        },
        Cmd::Disconnect { site } => match client.request(&Request::Disconnect { site: SiteId(site) }).await? {
            Response::Connected { connected } if connected.is_empty() => println!("No sites connected."),
            Response::Connected { connected } => println!("Still connected: {}", join(&connected)),
            other => fail(other)?,
        },
    }
    Ok(())
}

fn join(ids: &[SiteId]) -> String {
    ids.iter().map(|s| s.0.as_str()).collect::<Vec<_>>().join(", ")
}

fn fail(res: Response) -> Result<()> {
    match res {
        Response::Error { message } => bail!("{message}"),
        other => bail!("unexpected reply from the service: {other:?}"),
    }
}
