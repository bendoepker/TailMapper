//! ConMan (Connection Manager) screen, consists of two tables:
//!     - active connections
//!     - inactive connections
//!
//! each table has the following columns:
//!     - Site ID
//!     - Site Name
//!     - Gateway IP
//!     - Remote Routes
//!     - Status (Online, Offline)
//!     - Last Seen At
//!         - Only applies to status:offline
//!     - Connect / Disconnect button

use crate::ui::{App, Link, Message};
use iced::widget::{column, container, row, space, text};
use iced::{Alignment, Element, Length, alignment};
use jiff::{Timestamp, tz::TimeZone};
use shadcn_iced::prelude::*;
use shadcn_iced::scroll_area::scroll_area;
use shadcn_iced::typography::{h4, muted_text};
use shadcn_iced::{badge as badges, button as buttons};
use tailmapper_core::Site;
use tailmapper_core::backend::BackendState;

/// The same for both tables, so their columns line up. They share the width
/// of the window, which keeps the buttons on screen.
const WIDTHS: [Length; 7] = [
    Length::FillPortion(14),
    Length::FillPortion(16),
    Length::Fixed(128.0),
    Length::Fixed(144.0),
    Length::Fixed(84.0),
    Length::FillPortion(16),
    Length::Fixed(116.0),
];

pub fn view(app: &App) -> Element<'_, Message> {
    let (mut active, mut inactive): (Vec<&Site>, Vec<&Site>) =
        app.sites.iter().partition(|s| app.is_connected(&s.id));
    active.sort_by_key(|s| s.name.to_lowercase());
    // Sites that can be connected come first.
    inactive.sort_by_key(|s| (!s.online, s.name.to_lowercase()));

    let (no_active, no_inactive) = match &app.link {
        Link::Waiting => ("Loading…", "Loading sites…"),
        Link::Down(_) => ("Unknown while the service is unavailable.", "Sites appear here once the service is available."),
        Link::Up(s) if s.backend_state != BackendState::Running => {
            ("No sites connected.", "Sites appear here once the remote network is connected.")
        }
        Link::Up(_) if active.is_empty() => ("No sites connected.", "No sites found."),
        Link::Up(_) => ("", "Every site is connected."),
    };

    scroll_area(
        column![
            section(app, "Active connections", active, no_active),
            section(app, "Inactive connections", inactive, no_inactive),
        ]
        .spacing(32)
        .padding(iced::Padding::ZERO.bottom(16).right(16)),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn section<'a>(app: &'a App, title: &'a str, sites: Vec<&'a Site>, none: &'a str) -> Element<'a, Message> {
    let heading = row![h4(title), badge(sites.len().to_string()).variant(badges::Variant::Secondary)]
        .spacing(8)
        .align_y(Alignment::Center);

    let body: Element<'a, Message> = if sites.is_empty() {
        container(muted_text(none)).padding([12, 8]).into()
    } else {
        let headers = ["Site ID", "Site Name", "Gateway IP", "Remote Routes", "Status", "Last Seen At", ""];
        let mut t = table(headers).widths(WIDTHS).align(6, alignment::Horizontal::Right);
        for site in sites {
            t = t.row(cells(app, site));
        }
        t.into()
    };
    column![heading, body].spacing(8).into()
}

fn cells<'a>(app: &'a App, site: &'a Site) -> [Element<'a, Message>; 7] {
    let status = if site.online {
        badge("Online")
    } else {
        badge("Offline").variant(badges::Variant::Outline)
    };
    [
        cell(site.id.to_string()),
        cell(site.name.clone()),
        cell(site.gateway_addr.map_or("—".into(), |a| a.to_string())),
        cell(routes(site)),
        status.into(),
        cell(last_seen(site)),
        action(app, site),
    ]
}

/// Long names wrap instead of running into the next column.
fn cell<'a>(value: String) -> Element<'a, Message> {
    text(value).size(14).wrapping(text::Wrapping::WordOrGlyph).into()
}

fn action<'a>(app: &'a App, site: &'a Site) -> Element<'a, Message> {
    if app.pending.contains(&site.id) {
        return row![spinner(), space().width(8)].into();
    }
    let on = !app.is_connected(&site.id);
    // The service refuses to connect an offline site; disconnecting always works.
    let allowed = !on || site.online;
    button(if on { "Connect" } else { "Disconnect" })
        .size(buttons::Size::Sm)
        .variant(if on { buttons::Variant::Default } else { buttons::Variant::Outline })
        .on_press_maybe(allowed.then(|| Message::SetConnected(site.id.clone(), on)))
        .disabled(!allowed)
        .into()
}

fn routes(site: &Site) -> String {
    if site.routes.is_empty() {
        return "—".into();
    }
    site.routes.iter().map(|r| r.real.to_string()).collect::<Vec<_>>().join("\n")
}

fn last_seen(site: &Site) -> String {
    match (site.online, site.last_seen) {
        (true, _) => "—".into(),
        (false, Some(t)) => local_time(t),
        (false, None) => "Unknown".into(),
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
