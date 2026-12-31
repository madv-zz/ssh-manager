//! The tunnels of a tab: what the configuration offers, what runs, and the
//! questions before anything is opened to others.

use egui::{Id, Key, Modifiers, RichText, ScrollArea, Ui, Window};
use ssh::forward::{Failure, Forward, SpecError, State};

use crate::lang::{Texts, fill};
use crate::tunnels::{Command, Configured, Link, Running, X11State};
use crate::window::dialog;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Question {
    /// Start the forward with this number, which others can reach.
    Exposed(usize),
    X11,
}

/// What a tab knows about its tunnels.
#[derive(Default)]
pub struct Tunnels {
    pub open: bool,
    link: Option<Box<Link>>,
    question: Option<Question>,
    /// The user wants this tab connected again, with X11 forwarding.
    pub(crate) x11_wanted: bool,
}

impl Tunnels {
    pub(crate) fn connected(&mut self, link: Box<Link>) {
        self.link = Some(link);
    }

    /// The session is over, and with it what it carried.
    pub(crate) fn ended(&mut self) {
        *self = Self::default();
    }

    /// A question asked before the lock is not answered after it.
    pub(crate) fn lock(&mut self) {
        self.question = None;
        self.x11_wanted = false;
    }

    pub(crate) fn asking(&self) -> bool {
        self.question.is_some()
    }

    /// Behind the title of the tab, so that no tunnel runs unseen.
    pub(crate) fn mark(&self, texts: &Texts) -> String {
        let Some(link) = &self.link else {
            return String::new();
        };
        let states = link.states.borrow();
        let mut running = link
            .forwards
            .iter()
            .zip(states.iter())
            .filter(|(_, state)| matches!(state, Running::Active { status, .. } if status.state == State::Active))
            .peekable();
        let mut mark = String::new();
        if running.peek().is_some() {
            let exposed = running.any(|(f, _)| f.forward.as_ref().is_ok_and(Forward::exposed));
            let text = if exposed {
                texts.mark_exposed
            } else {
                texts.mark_tunnel
            };
            mark = format!(" [{text}]");
        }
        if link.x11 == X11State::On {
            mark.push_str(" [X11]");
        }
        mark
    }

    /// The window, when open, and the question, when there is one.
    pub(crate) fn show(&mut self, ui: &Ui, title: &str, texts: &Texts) {
        // The question is asked in the window it came from, when that is there.
        let asked = self.open && self.window(ui, title, texts);
        if !asked && let Some(question) = self.question {
            self.ask(ui, question, texts);
        }
    }

    fn window(&mut self, ui: &Ui, title: &str, texts: &Texts) -> bool {
        let mut open = true;
        let mut asked = None;
        let mut inside = false;
        let heading = fill(texts.tunnels_title, &[title]);
        let window = Window::new(heading.clone())
            .id(Id::new("tunnels"))
            .collapsible(false)
            .default_width(420.0);
        crate::detach::show(
            ui,
            "tunnels",
            &heading,
            [480.0, 420.0],
            window,
            Some(&mut open),
            |ui| {
                let forwards = self.link.as_ref().map_or(&[][..], |l| &l.forwards[..]);
                if forwards.is_empty() {
                    ui.label(texts.tunnels_none);
                } else {
                    ui.label(texts.tunnels_from);
                }
                ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    let Some(link) = &self.link else { return };
                    let states = link.states.borrow().clone();
                    for (index, (forward, state)) in link.forwards.iter().zip(states).enumerate() {
                        ui.separator();
                        if let Some(command) = row(ui, index, forward, &state, texts) {
                            match command {
                                Asked::Send(command) => {
                                    let _ = link.commands.send(command);
                                }
                                Asked::Warn => asked = Some(Question::Exposed(index)),
                            }
                        }
                    }
                });
                ui.separator();
                let x11 = self.link.as_ref().map_or(X11State::Off, |l| l.x11);
                ui.label(match x11 {
                    X11State::Off => texts.x11_off,
                    X11State::On => texts.x11_on,
                    X11State::Refused => texts.x11_refused,
                    X11State::NoServer => texts.x11_no_server,
                });
                ui.label(texts.x11_explain);
                if x11 != X11State::On && ui.button(texts.x11_button).clicked() {
                    asked = Some(Question::X11);
                }
                if asked.is_some() {
                    self.question = asked;
                }
                if let Some(question) = self.question {
                    inside = true;
                    self.ask(ui, question, texts);
                }
            },
        );
        self.open = open;
        inside
    }

    fn ask(&mut self, ui: &Ui, question: Question, texts: &Texts) {
        let mut decision = ui
            .input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
            .then_some(false);
        let (title, lines, yes) = match question {
            Question::Exposed(index) => {
                let forward = self
                    .link
                    .as_ref()
                    .and_then(|l| l.forwards.get(index))
                    .and_then(|f| f.forward.as_ref().ok());
                let warning = match forward {
                    Some(Forward::Local { listen, host, port }) => fill(
                        texts.exposed_local,
                        &[&listen.to_string(), &format!("{host}:{port}")],
                    ),
                    Some(Forward::Remote {
                        listen, host, port, ..
                    }) => fill(
                        texts.exposed_remote,
                        &[&listen.to_string(), &format!("{host}:{port}")],
                    ),
                    // A SOCKS proxy is never exposed, and the session is gone.
                    _ => {
                        self.question = None;
                        return;
                    }
                };
                (texts.exposed_title, vec![warning], texts.exposed_confirm)
            }
            Question::X11 => (
                texts.x11_ask_title,
                vec![texts.x11_explain.to_owned(), texts.x11_ends.to_owned()],
                texts.x11_confirm,
            ),
        };
        dialog(ui, title, |ui| {
            ui.set_max_width(420.0);
            for line in lines {
                ui.label(RichText::new(line).strong());
            }
            ui.horizontal(|ui| {
                if ui.button(texts.cancel).clicked() {
                    decision = Some(false);
                }
                if ui.button(yes).clicked() {
                    decision = Some(true);
                }
            });
        });
        let Some(yes) = decision else { return };
        self.question = None;
        if !yes {
            return;
        }
        match question {
            Question::Exposed(index) => {
                if let Some(link) = &self.link {
                    let _ = link.commands.send(Command::Start {
                        index,
                        exposed_ok: true,
                    });
                }
            }
            Question::X11 => self.x11_wanted = true,
        }
    }
}

enum Asked {
    Send(Command),
    /// Others could get in: warn first.
    Warn,
}

fn row(
    ui: &mut Ui,
    index: usize,
    configured: &Configured,
    state: &Running,
    texts: &Texts,
) -> Option<Asked> {
    let forward = match &configured.forward {
        Ok(forward) => forward,
        Err(why) => {
            ui.monospace(&configured.line);
            ui.label(fill(texts.tunnel_unusable, &[unusable(*why, texts)]));
            return None;
        }
    };
    ui.monospace(describe(forward, texts));
    let exposed = forward.exposed();
    if exposed {
        ui.label(RichText::new(texts.tunnel_exposed).color(ui.visuals().warn_fg_color));
    }
    let mut asked = None;
    ui.horizontal_wrapped(|ui| {
        let start = match state {
            Running::Busy => {
                ui.label(texts.tunnel_busy);
                false
            }
            Running::Active { port, status } => {
                let (open, total) = (status.open.to_string(), status.total.to_string());
                ui.label(match status.state {
                    State::Active => fill(texts.tunnel_active, &[&port.to_string(), &open, &total]),
                    State::ConnectionLost => texts.connection_lost.to_owned(),
                    State::Stopped => texts.tunnel_off.to_owned(),
                });
                if let Some(why) = status.last_failure {
                    let count = status.failed.to_string();
                    ui.label(fill(texts.tunnel_failures, &[&count, failure(why, texts)]));
                }
                if ui.button(texts.stop_tunnel).clicked() {
                    asked = Some(Asked::Send(Command::Stop(index)));
                }
                false
            }
            Running::Idle => {
                ui.label(texts.tunnel_off);
                true
            }
            Running::Refused => {
                ui.label(texts.tunnel_refused);
                true
            }
            Running::TimedOut => {
                ui.label(texts.timeout);
                true
            }
            Running::Failed(why) => {
                ui.label(fill(texts.tunnel_failed, &[why]));
                true
            }
        };
        if start && ui.button(texts.start_tunnel).clicked() {
            asked = Some(if exposed {
                Asked::Warn
            } else {
                Asked::Send(Command::Start {
                    index,
                    exposed_ok: false,
                })
            });
        }
    });
    asked
}

fn describe(forward: &Forward, texts: &Texts) -> String {
    match forward {
        Forward::Local { listen, host, port } => fill(
            texts.tunnel_local,
            &[&listen.to_string(), &format!("{host}:{port}")],
        ),
        Forward::Remote {
            address,
            listen,
            host,
            port,
        } => {
            let address = if address.is_empty() { "*" } else { address };
            fill(
                texts.tunnel_remote,
                &[&format!("{address}:{listen}"), &format!("{host}:{port}")],
            )
        }
        Forward::Dynamic { listen } => fill(texts.tunnel_dynamic, &[&listen.to_string()]),
    }
}

fn unusable(why: SpecError, texts: &Texts) -> &'static str {
    match why {
        SpecError::Form => texts.forward_form,
        SpecError::Address => texts.forward_address,
        SpecError::Port => texts.forward_port,
        SpecError::Host => texts.forward_host,
        SpecError::OpenProxy => texts.forward_open_proxy,
    }
}

fn failure(why: Failure, texts: &Texts) -> &'static str {
    match why {
        Failure::Forbidden => texts.failure_forbidden,
        Failure::Unreachable => texts.failure_unreachable,
        Failure::Timeout => texts.failure_timeout,
        Failure::Full => texts.failure_full,
        Failure::BadRequest => texts.failure_bad_request,
        Failure::Other => texts.failure_other,
    }
}
