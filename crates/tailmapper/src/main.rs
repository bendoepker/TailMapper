//! TailMapper app. Runs as a normal user: everything goes through the
//! service over the named pipe, so it never needs admin rights and never
//! talks to the backend directly.
//!
//! This is only the window. The commands are in `tailmapper-cli` (`tmcli`),
//! because a release build of this program has no console to print to.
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

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod con_man;
mod service;
mod sidebar;
mod ui;

fn main() -> iced::Result {
    ui::run()
}
