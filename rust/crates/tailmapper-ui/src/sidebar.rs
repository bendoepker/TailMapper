//! Navigation on the left, with the service state at the bottom.

use crate::ui::{App, Link, Message, Page};
use shadcn_iced::prelude::*;
use shadcn_iced::sidebar::{Sidebar, item, unlabeled_group};
use tailmapper_core::backend::BackendState;

const WIDTH: f32 = 208.0;

pub fn sidebar(app: &App) -> Sidebar<'_, Message> {
    let (state_icon, state) = match &app.link {
        Link::Waiting => (lucide::LOADER_CIRCLE, "Connecting…"),
        Link::Down(_) => (lucide::SERVER_OFF, "Service unavailable"),
        Link::Up(s) if s.backend_state == BackendState::Running => (lucide::CIRCLE_CHECK, "Ready"),
        Link::Up(_) => (lucide::TRIANGLE_ALERT, "Needs attention"),
    };

    shadcn_iced::prelude::sidebar()
        .width(WIDTH)
        .collapsed(app.collapsed)
        .on_toggle(Message::Collapse)
        .header_item(
            item("TailMapper")
                .icon(lucide::PANEL_LEFT)
                .on_press(Message::Collapse(!app.collapsed)),
        )
        .group(
            unlabeled_group()
                .item(
                    item("Connections")
                        .icon(lucide::NETWORK)
                        .active(app.page == Page::Connections)
                        .on_press(Message::Open(Page::Connections)),
                )
                .item(
                    item("Settings")
                        .icon(lucide::SETTINGS)
                        .active(app.page == Page::Settings)
                        .on_press(Message::Open(Page::Settings)),
                ),
        )
        .footer_item(item(state).icon(state_icon))
}
