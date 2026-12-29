//! The command line: `tailmapper status`, `sites`, `connect` and `disconnect`.
//! Uses the same `tailmapper_ipc::Client` calls as the window.

use anyhow::{Result, bail};
use clap::Subcommand;
use tailmapper_core::backend::BackendState;
use tailmapper_core::{Mapping, SiteId};
use tailmapper_ipc::{Client, PROTOCOL_VERSION, Request, Response};

#[derive(Subcommand)]
pub enum Cmd {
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
pub async fn run(cmd: Cmd) -> Result<()> {
    let mut client = Client::connect(&tailmapper_ipc::default_endpoint()).await?;

    match cmd {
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
                    let seen = match site.last_seen {
                        Some(t) => format!("  (last seen {})", crate::con_man::local_time(t)),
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

pub fn describe(s: &BackendState) -> String {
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
