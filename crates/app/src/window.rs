//! The window: a terminal, the questions a session asks, and a status line.

use egui::{CentralPanel, Frame, Key, Panel, TextEdit, Ui, Window};
use term::Terminal;
use tokio::sync::oneshot;

use crate::session::{Event, Session};
use crate::{input, view};

pub const SCROLLBACK: usize = 10_000;
/// Output handled per frame, so that the window keeps reacting during a flood.
const PER_FRAME: usize = 256 * 1024;

/// Something the session waits for.
pub enum Question {
    HostKey {
        fingerprint: String,
        answer: oneshot::Sender<bool>,
    },
    Passphrase {
        typed: String,
        answer: oneshot::Sender<String>,
    },
}

pub struct View {
    pub terminal: Terminal,
    pub session: Option<Session>,
    pub question: Option<Question>,
    /// Shown below the terminal when not empty.
    pub status: String,
}

impl Default for View {
    fn default() -> Self {
        Self {
            terminal: Terminal::new(80, 24, SCROLLBACK),
            session: None,
            question: None,
            status: String::new(),
        }
    }
}

impl View {
    pub fn ui(&mut self, ui: &mut Ui) {
        self.receive(ui);
        if !self.status.is_empty() {
            Panel::bottom("status").show_inside(ui, |ui| ui.label(&self.status));
        }
        let frame = Frame::NONE.fill(view::BACKGROUND);
        CentralPanel::default().frame(frame).show_inside(ui, |ui| {
            self.fit(ui);
            view::draw(ui, &self.terminal);
        });
        if self.question.is_some() {
            self.ask(ui);
        } else {
            self.type_keys(ui);
        }
    }

    fn receive(&mut self, ui: &Ui) {
        let Some(session) = &mut self.session else {
            return;
        };
        let mut handled = 0;
        while handled < PER_FRAME {
            let Ok(event) = session.events.try_recv() else {
                break;
            };
            match event {
                Event::Output(bytes) => {
                    handled += bytes.len();
                    let reply = self.terminal.feed(&bytes);
                    if !reply.is_empty() {
                        let _ = session.input.send(reply);
                    }
                }
                Event::HostKey {
                    fingerprint,
                    answer,
                } => {
                    self.question = Some(Question::HostKey {
                        fingerprint,
                        answer,
                    });
                }
                Event::Passphrase { answer } => {
                    self.question = Some(Question::Passphrase {
                        typed: String::new(),
                        answer,
                    });
                }
                Event::Closed(reason) => {
                    self.status = reason;
                    self.question = None;
                }
            }
        }
        if handled >= PER_FRAME {
            ui.ctx().request_repaint();
        }
        if let Some(deadline) = self.terminal.release_held_output(std::time::Instant::now()) {
            ui.ctx().request_repaint_after(
                deadline.saturating_duration_since(std::time::Instant::now()),
            );
        }
    }

    fn fit(&mut self, ui: &Ui) {
        let (columns, rows) = view::fitting(ui);
        self.terminal.resize(columns, rows);
        if let Some(session) = &self.session {
            let size = (
                u32::try_from(self.terminal.columns()).unwrap_or(80),
                u32::try_from(self.terminal.rows()).unwrap_or(24),
            );
            session.size.send_if_modified(|old| {
                let changed = *old != size;
                *old = size;
                changed
            });
        }
    }

    fn type_keys(&mut self, ui: &Ui) {
        let Some(session) = &self.session else {
            return;
        };
        let cursor_keys = self.terminal.application_cursor_keys();
        let bytes = ui.input(|i| input::to_bytes(&i.events, i.modifiers, cursor_keys));
        if !bytes.is_empty() {
            let _ = session.input.send(bytes);
        }
    }

    fn ask(&mut self, ui: &Ui) {
        let Some(question) = self.question.take() else {
            return;
        };
        let cancelled = ui.input(|i| i.key_pressed(Key::Escape));
        self.question = match question {
            Question::HostKey {
                fingerprint,
                answer,
            } => {
                let mut decision = cancelled.then_some(false);
                dialog(ui, "Unknown host key", |ui| {
                    ui.label("This server is not in known_hosts. Its key fingerprint is:");
                    ui.monospace(&fingerprint);
                    ui.label("Compare it with a trusted source before going on.");
                    ui.horizontal(|ui| {
                        // Refusing comes first; Enter does not accept.
                        if ui.button("Do not connect").clicked() {
                            decision = Some(false);
                        }
                        if ui.button("Trust this once").clicked() {
                            decision = Some(true);
                        }
                    });
                });
                match decision {
                    Some(trust) => {
                        let _ = answer.send(trust);
                        None
                    }
                    None => Some(Question::HostKey {
                        fingerprint,
                        answer,
                    }),
                }
            }
            Question::Passphrase { mut typed, answer } => {
                let mut done = false;
                dialog(ui, "Passphrase for the key file", |ui| {
                    let field = ui.add(TextEdit::singleline(&mut typed).password(true));
                    if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        done = true;
                    } else {
                        field.request_focus();
                    }
                    done |= ui.button("Open").clicked();
                });
                if cancelled {
                    None
                } else if done {
                    let _ = answer.send(typed);
                    None
                } else {
                    Some(Question::Passphrase { typed, answer })
                }
            }
        };
    }
}

fn dialog(ui: &Ui, title: &str, contents: impl FnOnce(&mut Ui)) {
    Window::new(title)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ui.ctx(), contents);
}
