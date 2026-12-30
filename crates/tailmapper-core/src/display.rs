//! Text shared by the app and the command line, so both say the same thing.

use crate::backend::BackendState;
use jiff::{Timestamp, tz::TimeZone};

impl std::fmt::Display for BackendState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BackendState::Running => f.write_str("running"),
            BackendState::NeedsLogin { auth_url: Some(url) } => write!(f, "needs login: {url}"),
            BackendState::NeedsLogin { auth_url: None } => f.write_str("needs login"),
            BackendState::NeedsApproval => f.write_str("waiting for an admin to approve this device"),
            BackendState::Stopped => f.write_str("stopped"),
            BackendState::Starting => f.write_str("starting"),
            BackendState::Unavailable(why) => write!(f, "unavailable ({why})"),
            BackendState::Unknown(s) => write!(f, "unknown state {s:?}"),
        }
    }
}

/// In this PC's time zone, e.g. `11/19/2026 3:20 PM`.
pub fn local_time(t: Timestamp) -> String {
    format_time(t, TimeZone::system())
}

fn format_time(t: Timestamp, tz: TimeZone) -> String {
    t.to_zoned_datetime(tz).strftime("%m/%d/%Y %-I:%M %p").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_format() {
        let t = "2026-11-19T20:20:16.1Z".parse().unwrap();
        assert_eq!(format_time(t, TimeZone::UTC), "11/19/2026 8:20 PM");
        assert_eq!(format_time(t, TimeZone::fixed(jiff::tz::offset(-5))), "11/19/2026 3:20 PM");
    }
}
