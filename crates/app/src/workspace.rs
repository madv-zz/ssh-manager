//! The whole window: the host list, the tabs and the terminal of the open tab.

use egui::{CentralPanel, Color32, Key, Modifiers, Panel, RichText, Ui};
use inventory::ssh_config::{Config, Context};
use linesender::Vendor;

use crate::cli::Target;
use crate::resolve::Environment;
use crate::session::Session;
use crate::sidebar::{self, Sidebar};
use crate::window::View;

const PRODUCTION: Color32 = Color32::from_rgb(0xb0, 0x20, 0x20);

pub struct Tab {
    pub title: String,
    pub target: Option<Target>,
    pub production: bool,
    pub view: View,
}

/// Starts a session for a target; tests use one that only records.
pub type Connect = Box<dyn FnMut(&Target) -> Session>;

pub struct Workspace {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub sidebar: Sidebar,
    connect: Connect,
}

impl Workspace {
    pub fn new(connect: Connect) -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
            sidebar: Sidebar::default(),
            connect,
        }
    }

    /// Open a new tab with a session to `target`.
    /// The tag of the host decides the mark for production and the kind of
    /// device for sending line by line.
    pub fn open(&mut self, target: Target, tag: &str) {
        let mut view = View {
            session: Some((self.connect)(&target)),
            ..View::default()
        };
        view.lines.vendor = Vendor::from_tag(tag);
        let production = sidebar::is_production(tag);
        let title = match &target.user {
            Some(user) => format!("{user}@{}", target.host),
            None => target.host.clone(),
        };
        self.add(Tab {
            title,
            target: Some(target),
            production,
            view,
        });
    }

    pub fn add(&mut self, tab: Tab) {
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
    }

    /// Closing drops the session, which hangs up, and frees the scrollback.
    pub fn close(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if self.active > index || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
    }

    /// Start the session of an ended tab again. Nothing typed is repeated.
    fn reconnect(&mut self, index: usize) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let Some(target) = &tab.target else { return };
        tab.view.session = Some((self.connect)(target));
        tab.view.ended = false;
        tab.view.status.clear();
        tab.view.terminal.feed(b"\r\n--- connecting again ---\r\n");
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        for tab in &mut self.tabs {
            tab.view.receive(ui);
        }
        self.shortcuts(ui);
        let chosen = Panel::left("hosts")
            .default_size(200.0)
            .show_inside(ui, |ui| self.sidebar.ui(ui))
            .inner;
        if let Some((target, tag)) = chosen {
            self.open(target, &tag);
        }
        if !self.tabs.is_empty() {
            self.tab_bar(ui);
        }
        let active = self.active;
        match self.tabs.get_mut(active) {
            Some(tab) => tab.view.ui(ui),
            None => {
                CentralPanel::default().show_inside(ui, |ui| {
                    ui.label("Pick a host on the left, or type user@host.");
                });
            }
        }
    }

    fn shortcuts(&mut self, ui: &Ui) {
        let keys = Modifiers::CTRL | Modifiers::SHIFT;
        if ui.input_mut(|i| i.consume_key(keys, Key::W)) {
            self.close(self.active);
        }
        if !self.tabs.is_empty() {
            let count = self.tabs.len();
            if ui.input_mut(|i| i.consume_key(keys, Key::Tab)) {
                self.active = (self.active + count - 1) % count;
            } else if ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Tab)) {
                self.active = (self.active + 1) % count;
            }
        }
        let ended = self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.view.ended && tab.target.is_some());
        // Only when no text field wants the Enter.
        let free = !ui.ctx().text_edit_focused();
        if ended && free && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
            self.reconnect(self.active);
        }
    }

    fn tab_bar(&mut self, ui: &mut Ui) {
        let mut close = None;
        Panel::top("tabs").show_inside(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (index, tab) in self.tabs.iter().enumerate() {
                    // A mark shows that a background tab needs an answer.
                    let mark = if tab.view.question.is_some() {
                        "? "
                    } else {
                        ""
                    };
                    let mut title = RichText::new(format!("{mark}{}", tab.title));
                    if tab.production {
                        title = title.color(Color32::WHITE).background_color(PRODUCTION);
                    }
                    if ui.selectable_label(index == self.active, title).clicked() {
                        self.active = index;
                    }
                    if ui.small_button("x").on_hover_text("Close").clicked() {
                        close = Some(index);
                    }
                    ui.separator();
                }
            });
        });
        if let Some(index) = close {
            self.close(index);
        }
        if self.tabs.get(self.active).is_some_and(|tab| tab.production) {
            Panel::top("production").show_inside(ui, |ui| {
                let text = format!("PRODUCTION: {}", self.tabs[self.active].title);
                ui.label(
                    RichText::new(text)
                        .color(Color32::WHITE)
                        .background_color(PRODUCTION),
                );
            });
        }
    }
}

/// The tag the configuration gives this target.
pub fn tag_of(environment: &Environment, target: &Target) -> String {
    let config = Config {
        file: environment.home.join(".ssh").join("config"),
        context: Context {
            home: environment.home.clone(),
            local_user: environment.local_user.clone(),
        },
        exec: &|_| None,
    };
    let settings = config.lookup(&target.host, target.user.as_deref(), target.port);
    settings.tag.unwrap_or_default()
}
