//! Typing and pasting into several sessions at once.
//!
//! Every tab is off until it is ticked, and nothing of the ticks is stored. What
//! is typed goes to the other ticked sessions only while the focused one is
//! ticked itself. Several lines, and any production host, need a yes that names
//! the hosts.

use std::time::Instant;

use egui::{Event, Modifiers, Panel, RichText, Ui, WidgetInfo, WidgetType};

use crate::lang::{Texts, fill};
use crate::window::{View, dialog};
use crate::workspace::{PRODUCTION, Tab};

/// What one view knows about sending to several.
#[derive(Default)]
pub struct Member {
    /// Takes part.
    pub ticked: bool,
    /// The user saw this host named and said yes.
    confirmed: bool,
    /// The hosts that get what is typed here; empty: only this one.
    pub group: Vec<String>,
    /// A question is on the screen; keys are not for the terminal.
    pub blocked: bool,
    /// What this view sent, to be repeated to the others.
    pub sent: Vec<Sent>,
}

impl Member {
    pub(crate) fn off(&mut self) {
        *self = Self::default();
    }
}

pub enum Sent {
    /// Keys, encoded per session because they differ in cursor key mode.
    Keys(Vec<Event>, Modifiers),
    Paste(String),
    /// A line of the panel, by its number.
    Line(u64, Vec<u8>),
    /// A line from the send bar.
    Typed(Vec<u8>),
}

/// What the whole window remembers.
#[derive(Default)]
pub struct Multi {
    /// Sending a block line by line waits for a yes.
    lines_asked: bool,
}

/// A session that can be typed into.
pub(crate) fn live(view: &View) -> bool {
    !view.screen && view.session.is_some() && !view.ended && view.question.is_none()
}

/// The box beside a tab that makes it a receiver.
pub(crate) fn tick_box(ui: &mut Ui, tab: &mut Tab, texts: &Texts) {
    if tab.view.screen || tab.view.session.is_none() || tab.view.ended {
        tab.view.multi.off();
        return;
    }
    let mut ticked = tab.view.multi.ticked;
    let response = ui.checkbox(&mut ticked, "");
    let name = fill(texts.multi_tick, &[&tab.title]);
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, ticked, &name));
    if response.on_hover_text(name.as_str()).changed() {
        // A block that was being sent to the group stops too.
        if !ticked {
            tab.view.lines.cancel();
        }
        tab.view.multi.off();
        tab.view.multi.ticked = ticked;
        ui.ctx().request_repaint();
    }
}

/// Every ticked tab with a session, by number.
pub(crate) fn receivers(tabs: &[Tab]) -> Vec<usize> {
    (0..tabs.len())
        .filter(|&i| tabs[i].view.multi.ticked && live(&tabs[i].view))
        .collect()
}

fn names(tabs: &[Tab], which: &[usize]) -> Vec<String> {
    which.iter().map(|&i| tabs[i].title.clone()).collect()
}

fn list(ui: &mut Ui, tabs: &[Tab], which: &[usize]) {
    for &index in which {
        let mut name = RichText::new(&tabs[index].title);
        if tabs[index].production {
            name = name
                .color(egui::Color32::WHITE)
                .background_color(PRODUCTION);
        }
        ui.label(name);
    }
}

impl Multi {
    /// Before the terminals are drawn: say who gets what, and ask about
    /// production hosts.
    pub(crate) fn prepare(&mut self, ui: &mut Ui, tabs: &mut [Tab], active: usize, texts: &Texts) {
        let group = receivers(tabs);
        for tab in tabs.iter_mut() {
            tab.view.multi.group.clear();
            tab.view.multi.blocked = false;
            tab.view.lines.group = false;
        }
        if group.len() < 2 {
            self.lines_asked = false;
            return;
        }
        let ask = group.iter().any(|&i| tabs[i].production)
            && !group.iter().all(|&i| tabs[i].view.multi.confirmed);
        if ask || self.lines_asked {
            // What the send bar just sent went before this question: it does
            // not go on to the others.
            for tab in tabs.iter_mut() {
                tab.view.multi.blocked = true;
                tab.view.multi.sent.clear();
            }
        }
        if group.contains(&active) {
            let hosts = names(tabs, &group);
            tabs[active].view.multi.group = hosts;
            tabs[active].view.lines.group = true;
        }
        self.banner(ui, tabs, active, &group, texts);
        if ask {
            let mut answer = ui
                .input(|i| i.key_pressed(egui::Key::Escape))
                .then_some(false);
            dialog(ui, texts.multi_confirm_title, |ui| {
                ui.label(texts.multi_confirm);
                list(ui, tabs, &group);
                ui.horizontal(|ui| {
                    if ui.button(texts.cancel).clicked() {
                        answer = Some(false);
                    }
                    if ui.button(texts.multi_yes).clicked() {
                        answer = Some(true);
                    }
                });
            });
            if let Some(yes) = answer {
                for &index in &group {
                    if yes {
                        tabs[index].view.multi.confirmed = true;
                    } else {
                        tabs[index].view.multi.off();
                    }
                }
                ui.ctx().request_repaint();
            }
        }
    }

    fn banner(
        &mut self,
        ui: &mut Ui,
        tabs: &mut [Tab],
        active: usize,
        group: &[usize],
        texts: &Texts,
    ) {
        Panel::top("multi").show_inside(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let hosts = names(tabs, group).join(", ");
                let said = fill(texts.multi_banner, &[&group.len().to_string(), &hosts]);
                ui.label(RichText::new(said).strong());
                if !group.contains(&active) {
                    ui.label(texts.multi_elsewhere);
                }
                if ui.button(texts.multi_off).clicked() {
                    for tab in tabs.iter_mut() {
                        tab.view.lines.cancel();
                        tab.view.multi.off();
                    }
                    self.lines_asked = false;
                }
                if group.iter().any(|&i| tabs[i].view.lines.running())
                    && ui.button(texts.multi_stop_all).clicked()
                {
                    group.iter().for_each(|&i| tabs[i].view.lines.cancel());
                }
            });
            // Each session waits for its own device and stops on its own.
            for &index in group {
                let lines = &tabs[index].view.lines;
                if lines.state().is_some() {
                    ui.label(format!("{}: {}", tabs[index].title, lines.summary(texts)));
                }
            }
        });
    }

    /// After the terminals are drawn: repeat what the focused one sent.
    pub(crate) fn apply(&mut self, ui: &Ui, tabs: &mut [Tab], active: usize, texts: &Texts) {
        let Some(tab) = tabs.get_mut(active) else {
            return;
        };
        let sent = std::mem::take(&mut tab.view.multi.sent);
        let asked = std::mem::take(&mut tab.view.lines.asked);
        let grouped = !tab.view.multi.group.is_empty();
        let group = receivers(tabs);
        if !grouped {
            // Moved elsewhere while a question was open: nothing is sent.
            self.lines_asked = false;
            return;
        }
        let others = group.iter().copied().filter(|&i| i != active);
        for index in others {
            let view = &mut tabs[index].view;
            for sent in &sent {
                let bytes = match sent {
                    Sent::Keys(events, held) => {
                        let cursor = view.terminal.application_cursor_keys();
                        view.typing.encode(events, *held, cursor)
                    }
                    Sent::Paste(text) => view.terminal.paste(text),
                    Sent::Line(line, bytes) => {
                        view.lines.mark(*line);
                        bytes.clone()
                    }
                    Sent::Typed(bytes) => bytes.clone(),
                };
                // Typing by hand and sending lines do not mix.
                view.lines.pause();
                if matches!(sent, Sent::Line(..) | Sent::Typed(_)) {
                    view.send_line(bytes);
                } else {
                    view.send(bytes);
                }
            }
            for &asked in &asked {
                view.lines.follow(asked);
            }
        }
        if asked.contains(&crate::line_panel::Asked::SendAll) {
            self.lines_asked = true;
            ui.ctx().request_repaint();
        }
        if self.lines_asked {
            self.confirm_lines(ui, tabs, active, &group, texts);
        }
    }

    fn confirm_lines(
        &mut self,
        ui: &Ui,
        tabs: &mut [Tab],
        active: usize,
        group: &[usize],
        texts: &Texts,
    ) {
        let rest = tabs[active].view.lines.unsent();
        let count = rest.len();
        let mut answer = ui
            .input(|i| i.key_pressed(egui::Key::Escape))
            .then_some(false);
        dialog(ui, texts.multi_confirm_title, |ui| {
            ui.label(fill(texts.multi_lines, &[&count.to_string()]));
            list(ui, tabs, group);
            ui.horizontal(|ui| {
                if ui.button(texts.cancel).clicked() {
                    answer = Some(false);
                }
                if ui.button(texts.multi_yes).clicked() {
                    answer = Some(true);
                }
            });
        });
        let Some(yes) = answer else { return };
        self.lines_asked = false;
        ui.ctx().request_repaint();
        if !yes {
            return;
        }
        let (fixed, delay) = {
            let lines = &tabs[active].view.lines;
            (lines.fixed_delay, lines.delay_ms)
        };
        let now = Instant::now();
        for &index in group {
            let lines = &mut tabs[index].view.lines;
            if lines.running() {
                continue;
            }
            if index == active {
                lines.start(now);
            } else {
                lines.start_with(&rest, fixed, delay, now);
            }
        }
    }
}
