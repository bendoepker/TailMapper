//! The window: state, messages and the frame around the pages.

use crate::service::{self, Snapshot};
use crate::{cli, con_man, sidebar};
use iced::widget::{column, container, row, space};
use iced::{Alignment, Element, Length, Task};
use shadcn_iced::prelude::*;
use shadcn_iced::typography::{h3, muted_text};
use shadcn_iced::{alert as alerts, button as buttons};
use std::collections::BTreeSet;
use std::time::Duration;
use tailmapper_core::backend::BackendState;
use tailmapper_core::{Site, SiteId};
use tailmapper_ipc::ServiceStatus;

const WINDOW_SIZE: (f32, f32) = (1240.0, 720.0);
const MIN_WINDOW_SIZE: (f32, f32) = (1060.0, 480.0);
const REFRESH_EVERY: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Connections,
    Settings,
}

/// What we know about the service.
#[derive(Debug)]
pub enum Link {
    /// No answer yet.
    Waiting,
    Up(ServiceStatus),
    Down(String),
}

pub struct App {
    pub page: Page,
    pub collapsed: bool,
    pub link: Link,
    pub sites: Vec<Site>,
    /// Sites with a connect or disconnect under way.
    pub pending: BTreeSet<SiteId>,
    /// Why the site list is out of date.
    sites_error: Option<String>,
    /// Why the last connect or disconnect failed, until dismissed.
    action_error: Option<String>,
    /// Number of the latest refresh. Answers to older ones are dropped, so
    /// they can't undo what a connect or disconnect just changed.
    refresh_id: u64,
    refreshing: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    Tick,
    Refreshed(u64, Result<Snapshot, String>),
    SetConnected(SiteId, bool),
    ConnectedChanged(SiteId, Result<Vec<SiteId>, String>),
    DismissError,
    Copy(String),
    Open(Page),
    Collapse(bool),
}

pub fn run() -> iced::Result {
    iced::application(App::start, App::update, App::view)
        .title("TailMapper")
        .theme(|_: &App| shadcn_iced::theme::zinc(Mode::Dark).build())
        .subscription(|_: &App| iced::time::every(REFRESH_EVERY).map(|_| Message::Tick))
        .window(iced::window::Settings {
            size: WINDOW_SIZE.into(),
            min_size: Some(MIN_WINDOW_SIZE.into()),
            ..Default::default()
        })
        .shadcn_iced()
        .run()
}

impl App {
    fn new() -> Self {
        Self {
            page: Page::Connections,
            collapsed: false,
            link: Link::Waiting,
            sites: Vec::new(),
            pending: BTreeSet::new(),
            sites_error: None,
            action_error: None,
            refresh_id: 0,
            refreshing: false,
        }
    }

    fn start() -> (Self, Task<Message>) {
        let mut app = Self::new();
        let task = app.refresh();
        (app, task)
    }

    pub fn is_connected(&self, id: &SiteId) -> bool {
        matches!(&self.link, Link::Up(s) if s.connected.contains(id))
    }

    fn refresh(&mut self) -> Task<Message> {
        self.refresh_id += 1;
        self.refreshing = true;
        let id = self.refresh_id;
        Task::perform(service::snapshot(), move |r| Message::Refreshed(id, r))
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick if self.refreshing => {}
            Message::Tick => return self.refresh(),
            Message::Refreshed(id, result) if id == self.refresh_id => {
                self.refreshing = false;
                self.apply(result);
            }
            Message::Refreshed(..) => {}
            Message::SetConnected(site, on) => {
                if self.pending.insert(site.clone()) {
                    self.action_error = None;
                    return Task::perform(service::set_connected(site.clone(), on), move |r| {
                        Message::ConnectedChanged(site.clone(), r)
                    });
                }
            }
            Message::ConnectedChanged(site, result) => {
                self.pending.remove(&site);
                match result {
                    Ok(connected) => {
                        if let Link::Up(s) = &mut self.link {
                            s.connected = connected;
                        }
                    }
                    Err(e) => self.action_error = Some(e),
                }
                return self.refresh();
            }
            Message::DismissError => self.action_error = None,
            Message::Copy(value) => return iced::clipboard::write(value),
            Message::Open(page) => self.page = page,
            Message::Collapse(collapsed) => self.collapsed = collapsed,
        }
        Task::none()
    }

    fn apply(&mut self, result: Result<Snapshot, String>) {
        let Snapshot { status, sites } = match result {
            Ok(s) => s,
            Err(e) => {
                // Without the service we can't say what is connected.
                self.link = Link::Down(e);
                self.sites.clear();
                self.sites_error = None;
                return;
            }
        };
        let old = std::mem::take(&mut self.sites);
        (self.sites, self.sites_error) = match sites {
            Ok(sites) => (sites, None),
            Err(e) => (old.clone(), Some(e)),
        };
        // A connected site can drop out of the backend's list. Its routes are
        // still installed, so keep it on screen to be disconnected.
        for id in &status.connected {
            if self.sites.iter().all(|s| s.id != *id) {
                let known = old.iter().find(|s| s.id == *id).cloned();
                self.sites.push(Site {
                    online: false,
                    ..known.unwrap_or_else(|| Site {
                        id: id.clone(),
                        name: id.to_string(),
                        online: false,
                        last_seen: None,
                        gateway_addr: None,
                        routes: Vec::new(),
                    })
                });
            }
        }
        self.link = Link::Up(status);
    }

    fn view(&self) -> Element<'_, Message> {
        let (title, page) = match self.page {
            Page::Connections => ("Connections", con_man::view(self)),
            Page::Settings => ("Settings", self.settings()),
        };
        let mut content = column![h3(title)].spacing(20).padding(24);
        for notice in self.notices() {
            content = content.push(notice);
        }
        tab_order(shadcn_iced::sidebar::layout(sidebar::sidebar(self), content.push(page))).into()
    }

    fn notices(&self) -> Vec<Element<'_, Message>> {
        let problem = |title: &'static str, detail: &str| {
            alert(title).icon(lucide::TRIANGLE_ALERT).description(detail.to_string())
        };
        let mut notices: Vec<Element<'_, Message>> = Vec::new();
        match &self.link {
            Link::Waiting => {}
            Link::Down(e) => {
                notices.push(problem("Service unavailable", e).variant(alerts::Variant::Destructive).into())
            }
            Link::Up(s) => match &s.backend_state {
                BackendState::Running => {}
                BackendState::NeedsLogin { auth_url: Some(url) } => notices.push(
                    problem("Sign-in needed", &format!("Open this link in a browser to sign in: {url}"))
                        .action(
                            button("Copy link")
                                .size(buttons::Size::Sm)
                                .variant(buttons::Variant::Outline)
                                .on_press(Message::Copy(url.clone())),
                        )
                        .into(),
                ),
                state => {
                    let detail = format!("The {} backend is {}.", s.backend, cli::describe(state));
                    notices.push(problem("Not connected to the remote network", &detail).into());
                }
            },
        }
        if let Some(e) = &self.sites_error {
            notices.push(problem("Couldn't update the site list", e).into());
        }
        if let Some(e) = &self.action_error {
            notices.push(
                problem("Couldn't change the connection", e)
                    .variant(alerts::Variant::Destructive)
                    .action(
                        button("Dismiss")
                            .size(buttons::Size::Sm)
                            .variant(buttons::Variant::Outline)
                            .on_press(Message::DismissError),
                    )
                    .into(),
            );
        }
        notices
    }

    /// Nothing to change yet, so it shows what the app is talking to.
    fn settings(&self) -> Element<'_, Message> {
        let line = |label: &'static str, value: String| {
            row![container(muted_text(label)).width(160), iced::widget::text(value).size(14)]
                .align_y(Alignment::Center)
        };
        let (service, backend) = match &self.link {
            Link::Up(s) => (s.service_version.clone(), format!("{} ({})", s.backend, cli::describe(&s.backend_state))),
            _ => ("Not available".into(), "Not available".into()),
        };
        column![
            line("App version", env!("CARGO_PKG_VERSION").into()),
            line("Service version", service),
            line("Backend", backend),
            line("Service address", tailmapper_ipc::default_endpoint()),
            space().height(Length::Fill),
        ]
        .spacing(12)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tailmapper_ipc::PROTOCOL_VERSION;

    fn site(id: &str) -> Site {
        Site {
            id: SiteId(id.into()),
            name: format!("{id}-gw"),
            online: true,
            last_seen: None,
            gateway_addr: None,
            routes: vec![],
        }
    }

    fn snapshot(sites: &[&str], connected: &[&str]) -> Snapshot {
        Snapshot {
            status: ServiceStatus {
                protocol: PROTOCOL_VERSION,
                service_version: "0.1.0".into(),
                backend: "test".into(),
                backend_state: BackendState::Running,
                connected: connected.iter().map(|s| SiteId(s.to_string())).collect(),
            },
            sites: Ok(sites.iter().map(|s| site(s)).collect()),
        }
    }

    fn refreshed(app: &mut App, result: Result<Snapshot, String>) {
        let _ = app.refresh();
        let _ = app.update(Message::Refreshed(app.refresh_id, result));
    }

    #[test]
    fn answer_from_before_a_change_is_dropped() {
        let mut app = App::new();
        refreshed(&mut app, Ok(snapshot(&["a"], &[])));
        let _ = app.refresh();
        let before = app.refresh_id;
        let a = SiteId("a".into());
        let _ = app.update(Message::SetConnected(a.clone(), true));
        assert!(app.pending.contains(&a));
        let _ = app.update(Message::ConnectedChanged(a.clone(), Ok(vec![a.clone()])));
        let _ = app.update(Message::Refreshed(before, Ok(snapshot(&["a"], &[]))));
        assert!(app.is_connected(&a));
        assert!(app.pending.is_empty());
    }

    #[test]
    fn connected_site_missing_from_the_list_stays_visible() {
        let mut app = App::new();
        refreshed(&mut app, Ok(snapshot(&["a", "b"], &["a"])));
        refreshed(&mut app, Ok(snapshot(&["b"], &["a", "never-listed"])));
        let a = app.sites.iter().find(|s| s.id.0 == "a").unwrap();
        assert_eq!((a.name.as_str(), a.online), ("a-gw", false));
        assert!(app.sites.iter().any(|s| s.id.0 == "never-listed"));
    }

    #[test]
    fn list_failure_keeps_sites_but_lost_service_clears_them() {
        let mut app = App::new();
        refreshed(&mut app, Ok(snapshot(&["a"], &["a"])));
        refreshed(&mut app, Ok(Snapshot { sites: Err("boom".into()), ..snapshot(&[], &["a"]) }));
        assert_eq!(app.sites, vec![site("a")]);
        assert!(app.sites_error.is_some());

        refreshed(&mut app, Err("gone".into()));
        assert!(app.sites.is_empty());
        assert!(!app.is_connected(&SiteId("a".into())));
    }

    #[test]
    fn failed_change_is_shown() {
        let mut app = App::new();
        refreshed(&mut app, Ok(snapshot(&["a"], &[])));
        let a = SiteId("a".into());
        let _ = app.update(Message::SetConnected(a.clone(), true));
        let _ = app.update(Message::ConnectedChanged(a.clone(), Err("overlaps".into())));
        assert_eq!(app.action_error.as_deref(), Some("overlaps"));
        assert!(!app.is_connected(&a));
    }

    /// Clicks `label` in the drawn window and handles what it sends.
    fn click(app: &mut App, label: &str) {
        let messages: Vec<Message> = {
            let mut ui = iced_test::Simulator::with_size(Default::default(), MIN_WINDOW_SIZE, app.view());
            ui.click(label).unwrap_or_else(|e| panic!("{label}: {e}"));
            ui.into_messages().collect()
        };
        for m in messages {
            let _ = app.update(m);
        }
    }

    #[test]
    fn buttons_work() {
        let a = SiteId("a".into());

        let mut app = App::new();
        refreshed(&mut app, Ok(snapshot(&["a"], &[])));
        click(&mut app, "Connect");
        assert!(app.pending.contains(&a));
        let _ = app.update(Message::ConnectedChanged(a.clone(), Ok(vec![a.clone()])));
        click(&mut app, "Disconnect");
        assert!(app.pending.contains(&a));
        let _ = app.update(Message::ConnectedChanged(a.clone(), Err("busy".into())));
        click(&mut app, "Dismiss");
        assert_eq!(app.action_error, None);

        click(&mut app, "Settings");
        assert_eq!(app.page, Page::Settings);
        click(&mut app, "TailMapper");
        assert!(app.collapsed);
    }

    #[test]
    fn offline_site_cannot_be_connected() {
        let mut app = App::new();
        let mut snap = snapshot(&["a"], &[]);
        snap.sites.as_mut().unwrap()[0].online = false;
        refreshed(&mut app, Ok(snap));
        click(&mut app, "Connect");
        assert!(app.pending.is_empty());
    }
}
