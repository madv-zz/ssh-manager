//! The bars around the sessions: menu, toolbar and status.

use egui::{MenuBar, Panel, Popup, ThemePreference, Ui, ViewportCommand};

use crate::files_window::FilesWindow;
use crate::icons::{self, Icon};
use crate::lang::{Texts, fill};
use crate::prefs::{Language, Profile, Scrollback, TextSize};
use crate::workspace::Workspace;

/// A menu that opens from an icon with its name under it.
fn menu(ui: &mut Ui, icon: Icon, label: &str, contents: impl FnOnce(&mut Ui)) {
    let response = icons::button(ui, icon, label, false);
    Popup::menu(&response).show(contents);
}

impl Workspace {
    /// The menu and the toolbar at the top, the status at the bottom.
    pub(crate) fn bars(&mut self, ui: &mut Ui) {
        let texts = self.prefs.texts();
        Panel::top("menu").show_inside(ui, |ui| self.menu(ui, texts));
        Panel::top("toolbar").show_inside(ui, |ui| self.toolbar(ui, texts));
        Panel::bottom("statusbar").show_inside(ui, |ui| self.status_bar(ui, texts));
        self.quick_bars(ui, texts);
    }

    fn menu(&mut self, ui: &mut Ui, texts: &Texts) {
        MenuBar::new().ui(ui, |ui| {
            menu(ui, Icon::Files, texts.menu_file, |ui| {
                if ui.button(texts.new_connection).clicked() {
                    self.sidebar.focus_quick = true;
                }
                if !self.tabs.is_empty() && ui.button(texts.close_tab).clicked() {
                    self.close(self.active);
                }
                if ui.button(texts.quit).clicked() {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
            });
            menu(ui, Icon::Screen, texts.menu_view, |ui| {
                self.view_menu(ui, texts)
            });
            menu(ui, Icon::Tools, texts.menu_tools, |ui| self.settings(ui));
            menu(ui, Icon::Help, texts.menu_help, |ui| {
                if ui.button(texts.updates).clicked() {
                    self.updates.open = true;
                }
                if self.wipe.directory.is_some() && ui.button(texts.wipe_all).clicked() {
                    self.wipe.open = true;
                }
                ui.separator();
                ui.weak(format!("ssh-manager {}", env!("CARGO_PKG_VERSION")));
            });
        });
    }

    fn view_menu(&mut self, ui: &mut Ui, texts: &Texts) {
        ui.menu_button(texts.theme, |ui| {
            for (theme, name) in [
                (ThemePreference::System, texts.theme_system),
                (ThemePreference::Light, texts.theme_light),
                (ThemePreference::Dark, texts.theme_dark),
            ] {
                ui.radio_value(&mut self.prefs.theme, theme, name);
            }
        });
        ui.menu_button(texts.text_size, |ui| {
            for size in TextSize::ALL {
                ui.radio_value(&mut self.prefs.text_size, size, size.name(texts));
            }
        });
        ui.menu_button(texts.scrollback, |ui| {
            for choice in Scrollback::ALL {
                let name = fill(texts.scrollback_lines, &[choice.code()]);
                ui.radio_value(&mut self.prefs.scrollback, choice, name);
            }
        });
        ui.menu_button(texts.language, |ui| {
            for language in Language::ALL {
                ui.radio_value(&mut self.prefs.language, language, language.name());
            }
        });
        ui.menu_button(texts.keys_and_mouse, |ui| {
            for profile in Profile::ALL {
                ui.radio_value(&mut self.prefs.profile, profile, profile.name());
            }
        });
    }

    fn toolbar(&mut self, ui: &mut Ui, texts: &Texts) {
        ui.horizontal_wrapped(|ui| {
            if icons::button(ui, Icon::New, texts.new_connection, false).clicked() {
                self.sidebar.focus_quick = true;
            }
            if self.tabs.is_empty() {
                return;
            }
            ui.separator();
            let session = self
                .tabs
                .get(self.active)
                .and_then(|t| t.view.session.as_ref());
            if let Some(breaks) = session.and_then(|s| s.breaks.as_ref())
                && icons::button(ui, Icon::Break, texts.send_break, false).clicked()
            {
                let _ = breaks.send(());
            }
            if let Some(tab) = self.tabs.get_mut(self.active)
                && let Some(session) = &tab.view.session
                && let Some(opener) = &session.files
                && (tab.view.files.is_some() || !tab.view.ended)
                && icons::button(ui, Icon::Files, texts.files, tab.view.files.is_some()).clicked()
            {
                // Closing it cancels what it was doing.
                tab.view.files = match tab.view.files {
                    Some(_) => None,
                    None => Some(Box::new(FilesWindow::open(opener))),
                };
            }
            // Only SSH has files, and only SSH has tunnels.
            if let Some(tab) = self.tabs.get_mut(self.active)
                && tab.view.session.as_ref().is_some_and(|s| s.files.is_some())
                && !tab.view.ended
                && icons::button(ui, Icon::Tunnels, texts.tunnels, tab.view.tunnels.open).clicked()
            {
                tab.view.tunnels.open = !tab.view.tunnels.open;
            }
            if let Some(tab) = self.tabs.get_mut(self.active)
                && icons::button(ui, Icon::Lines, texts.line_by_line, tab.view.lines.open).clicked()
            {
                tab.view.lines.open = !tab.view.lines.open;
            }
            self.pane_buttons(ui);
        });
    }

    /// What the session in front is.
    fn status_bar(&self, ui: &mut Ui, texts: &Texts) {
        ui.horizontal(|ui| {
            let Some(tab) = self.tabs.get(self.active) else {
                ui.weak(texts.no_session);
                return;
            };
            let view = &tab.view;
            ui.label(if view.ended {
                texts.state_ended
            } else if view.session.is_none() {
                texts.not_connected
            } else {
                texts.state_open
            });
            ui.separator();
            ui.label(&tab.title);
            ui.separator();
            let size = [view.terminal.columns(), view.terminal.rows()];
            ui.label(fill(
                texts.terminal_size,
                &[&size[0].to_string(), &size[1].to_string()],
            ));
            if let Some(used) = &view.encryption
                && !view.ended
            {
                ui.separator();
                ui.label(fill(texts.encryption, &[&used.cipher, &used.key_exchange]));
            }
            if view.log.is_some() {
                ui.separator();
                ui.label(texts.logging);
            }
        });
    }
}
