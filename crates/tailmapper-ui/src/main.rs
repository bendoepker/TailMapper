//! TailMapper app. Runs as a normal user: everything goes through the
//! service over the named pipe, so it never needs admin rights and never
//! talks to the backend directly.
//!
//! With no arguments it opens the window. With a command (`status`, `sites`,
//! `connect`, `disconnect`) it runs that and exits.
//!
//! How the main screen should look:
//!
//! ```text
//! ┌───────────────────────────────┐
//! ├───┬───────────────────────────┤
//! │ S │ Active Connection         │
//! │ i │ Active Connection         │
//! │ d ├───────────────────────────┤
//! │ e │ Inactive Connection       │
//! │ b │ Inactive Connection       │
//! │ a │ Inactive Connection       │
//! │ r │ Inactive Connection       │
//! └───┴───────────────────────────┘
//! ```
//!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
mod con_man;
mod service;
mod sidebar;
mod ui;

use clap::Parser;

#[derive(Parser)]
#[command(name = "tailmapper", version, about = "Connect to remote machine networks. Opens the app when no command is given.")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<cli::Cmd>,
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().cmd {
        Some(cmd) => cli::run(cmd),
        None => {
            close_own_console();
            Ok(ui::run()?)
        }
    }
}

/// This is a console program so the commands work in a terminal. Started from
/// Explorer, Windows gives it a console of its own, which the window doesn't
/// need. A terminal the user started it from is left alone.
#[cfg(windows)]
fn close_own_console() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    let mut pids = [0u32; 2];
    // SAFETY: the pointer and length describe `pids`; FreeConsole takes nothing.
    unsafe {
        if GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) == 1 {
            FreeConsole();
        }
    }
}

#[cfg(not(windows))]
fn close_own_console() {}
