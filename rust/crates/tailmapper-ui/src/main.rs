//! TailMapper app. Runs as a normal user: everything goes through the
//! service over the named pipe, so it never needs admin rights and never
//! talks to the backend directly.
//!
//! This is a command-line front end for now; the egui window will use the
//! same `tailmapper_ipc::Client` calls.

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use tailmapper_core::backend::BackendState;
use tailmapper_core::{Mapping, SiteId};
use tailmapper_ipc::{Client, PROTOCOL_VERSION, Request, Response};

#[derive(Parser)]
#[command(name = "tailmapper", version, about = "Connect to remote machine networks")]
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
    let cli = Cli::parse();
    let mut client = Client::connect(&tailmapper_ipc::default_endpoint()).await?;

    match cli.cmd {
        Cmd::Status => match client.request(&Request::Status).await? {
            Response::Status(s) => {
                if s.protocol != PROTOCOL_VERSION {
                    bail!("service speaks protocol {}, this app speaks {}; update both", s.protocol, PROTOCOL_VERSION);
                }
                println!("Service {} ({} backend)", s.service_version, s.backend);
                println!("Backend: {}", describe(&s.backend_state));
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
                    println!("{status}  {:<14} {}", site.id, site.name);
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

fn describe(s: &BackendState) -> String {
    match s {
        BackendState::Running => "running".into(),
        BackendState::NeedsLogin { auth_url: Some(url) } => format!("needs login: {url}"),
        BackendState::NeedsLogin { auth_url: None } => "needs login".into(),
        BackendState::NeedsApproval => "waiting for an admin to approve this device".into(),
        BackendState::Stopped => "stopped".into(),
        BackendState::Starting => "starting".into(),
        BackendState::Unavailable(why) => format!("unavailable ({why})"),
        BackendState::Unknown(s) => format!("unknown state {s:?}"),
    }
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
