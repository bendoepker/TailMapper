//! TailMapper service: the only privileged part of TailMapper.
//!
//! It owns the backend connection, the TUN adapter, the routes and the
//! proxy. The unprivileged app controls it over a named pipe.
//!
//!   tailmapper-service install     register + start the Windows service (admin, once)
//!   tailmapper-service uninstall   stop + remove it (admin)
//!   tailmapper-service run         run in this console (development)

mod daemon;
#[cfg(windows)]
mod winservice;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::future::Future;
use std::sync::Arc;
use tailmapper_backend_tailscale::TailscaleBackend;

#[derive(Parser)]
#[command(version, about = "TailMapper service")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run in the foreground (development). Connecting sites needs admin.
    Run,
    /// Install and start the Windows service (needs admin, once).
    #[cfg(windows)]
    Install,
    /// Stop and remove the Windows service (needs admin).
    #[cfg(windows)]
    Uninstall,
    /// Entry point used by the Windows service manager.
    #[cfg(windows)]
    #[command(hide = true)]
    Service,
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Run => {
            init_logging(None);
            tokio::runtime::Runtime::new()?.block_on(run_daemon(async {
                let _ = tokio::signal::ctrl_c().await;
            }))
        }
        #[cfg(windows)]
        Cmd::Install => {
            winservice::install()?;
            println!("Installed and started the {} service.", winservice::SERVICE_NAME);
            Ok(())
        }
        #[cfg(windows)]
        Cmd::Uninstall => {
            winservice::uninstall()?;
            println!("Removed the {} service.", winservice::SERVICE_NAME);
            Ok(())
        }
        #[cfg(windows)]
        Cmd::Service => {
            init_logging(Some(log_path()));
            winservice::run_dispatcher()
        }
    }
}

/// Serve IPC until `stop` resolves, then remove all routes.
pub(crate) async fn run_daemon(stop: impl Future<Output = ()>) -> Result<()> {
    let daemon = Arc::new(daemon::Daemon::new(Box::new(TailscaleBackend::new())));
    let endpoint = tailmapper_ipc::default_endpoint();
    let result = tokio::select! {
        r = tailmapper_ipc::serve(&endpoint, daemon.clone()) => r.map_err(anyhow::Error::from),
        _ = stop => Ok(()),
    };
    daemon.shutdown().await;
    tracing::info!("service stopped");
    result
}

#[cfg(windows)]
fn log_path() -> std::path::PathBuf {
    let base = std::env::var_os("ProgramData").map(Into::into).unwrap_or_else(std::env::temp_dir);
    base.join("TailMapper").join("service.log")
}

fn init_logging(file: Option<std::path::PathBuf>) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    match file.and_then(|p| {
        std::fs::create_dir_all(p.parent()?).ok()?;
        std::fs::OpenOptions::new().create(true).append(true).open(p).ok()
    }) {
        Some(f) => builder.with_ansi(false).with_writer(std::sync::Mutex::new(f)).init(),
        None => builder.init(),
    }
}
