//! The window: a terminal, the questions a session asks, and a status line.

use egui::{
    CentralPanel, Event as UiEvent, EventFilter, Frame, Key, Panel, ScrollArea, Sense, TextEdit,
    Ui, Window,
};
use highlight::Highlighter;
use termscreen::Terminal;
use tokio::sync::oneshot;

use crate::aliases::Typing;
use crate::exception_offer::{Answer, Offer};
use crate::files_window::FilesWindow;
use crate::gate::secret_field;
use crate::lang::{Texts, fill};
use crate::line_panel::LinePanel;
use crate::logging::SessionLog;
use crate::multi::{Member, Sent};
use crate::prefs::{Prefs, Scrollback};
use crate::session::{Event, Session};
use crate::storage::Exception;
use crate::storage::{Data, StoredPassword};
use crate::tunnel_window::Tunnels;
use crate::{mouse, view};

/// Output handled per frame, so that the window keeps reacting during a flood.
const PER_FRAME: usize = 256 * 1024;

/// Something the session waits for.
pub enum Question {
    HostKey {
        host: String,
        fingerprint: String,
        line: String,
        answer: oneshot::Sender<bool>,
    },
    Command {
        command: String,
        answer: oneshot::Sender<bool>,
    },
    Password {
        host: String,
        user: String,
        typed: String,
        remember: bool,
        answer: oneshot::Sender<(String, bool)>,
    },
    Passphrase {
        file: String,
        typed: String,
        answer: oneshot::Sender<String>,
    },
}

/// The search bar, when open.
#[derive(Default)]
pub struct Search {
    pub wanted: String,
    /// The last search found nothing further.
    pub nothing: bool,
}

pub struct View {
    pub terminal: Terminal,
    pub session: Option<Session>,
    pub question: Option<Question>,
    /// Shown below the terminal when not empty.
    pub status: String,
    pub search: Option<Search>,
    /// Pasted text of several lines, waiting for a yes.
    pub to_paste: Option<String>,
    pub pointer: Pointer,
    /// The session ended; Enter may start a new one.
    pub ended: bool,
    /// What an SSH session is encrypted with, once it is connected.
    pub encryption: Option<ssh::Negotiated>,
    /// Exceptions this session asked for, offered under the terminal.
    pub offers: Vec<Offer>,
    /// An exception the user added here; the window stores it and connects
    /// again.
    pub allowed: Option<Exception>,
    pub lines: LinePanel,
    /// The line being typed, for the command aliases.
    pub typing: Typing,
    /// The file window of this session, when open.
    pub files: Option<Box<FilesWindow>>,
    pub tunnels: Tunnels,
    /// The destination is a VNC or Remote Desktop screen: nothing typed for
    /// terminals goes there.
    pub screen: bool,
    /// Set for a Remote Desktop tab, which has no terminal and no session.
    #[cfg(feature = "rdp")]
    pub desktop: Option<Box<crate::desktop::Desktop>>,
    pub prefs: Prefs,
    /// There is a vault to remember things in.
    pub can_remember: bool,
    /// Host key lines the user chose to remember, to be stored.
    pub remember: Vec<String>,
    pub remember_passwords: Vec<StoredPassword>,
    pub highlighter: Option<Highlighter>,
    /// Set for hosts whose output is logged.
    pub log: Option<SessionLog>,
    /// Which pane shows this, and whether it has the keyboard.
    pub pane: usize,
    pub focused: bool,
    pub multi: Member,
    pub saved: Saved,
    /// The remote screen of a VNC tab, once its session speaks.
    #[cfg(feature = "vnc")]
    pub vnc: Option<Box<crate::vnc_window::VncPane>>,
    /// Another dialog of the program is open: no input for the remote screen.
    pub blocked: bool,
}

/// What the layout keeps of a tab, and whether it still waits for a click.
#[derive(Default)]
pub struct Saved {
    /// The tag of the host.
    pub tag: String,
    /// How the host was picked, for the profiles.
    pub shown: crate::profiles::Shown,
    /// Restored, and not connected until the user asks.
    pub dormant: bool,
    pub(crate) asked: bool,
}

/// What the mouse handling remembers between frames.
#[derive(Default)]
pub struct Pointer {
    /// A right click asked the window system for the clipboard.
    paste_asked: bool,
    /// Scrolling not yet turned into whole lines.
    wheel: f32,
    /// No text field elsewhere is taking the keyboard.
    has_keys: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            highlighter: None,
            log: None,
            terminal: Terminal::new(80, 24, Scrollback::default().lines()),
            session: None,
            question: None,
            status: String::new(),
            search: None,
            to_paste: None,
            pointer: Pointer::default(),
            ended: false,
            encryption: None,
            offers: Vec::new(),
            allowed: None,
            lines: LinePanel::default(),
            typing: Typing::default(),
            files: None,
            tunnels: Tunnels::default(),
            screen: false,
            #[cfg(feature = "rdp")]
            desktop: None,
            prefs: Prefs::default(),
            can_remember: false,
            remember: Vec::new(),
            remember_passwords: Vec::new(),
            pane: 0,
            focused: true,
            multi: Member::default(),
            saved: Saved::default(),
            #[cfg(feature = "vnc")]
            vnc: None,
            blocked: false,
        }
    }
}

impl View {
    /// A Remote Desktop tab.
    pub fn is_desktop(&self) -> bool {
        #[cfg(feature = "rdp")]
        return self.desktop.is_some();
        #[cfg(not(feature = "rdp"))]
        false
    }

    /// Handle what the session sent. Also for tabs that are not shown.
    pub fn receive(&mut self, ui: &Ui) {
        // Before the output, so that a longer scrollback loses nothing.
        self.terminal.set_scrollback(self.prefs.scrollback.lines());
        self.receive_events(ui);
        #[cfg(feature = "rdp")]
        if let Some(desktop) = &mut self.desktop {
            desktop.receive(ui, self.prefs.texts());
            self.ended = desktop.ended();
        }
        if let Some(files) = &mut self.files {
            files.receive(self.prefs.texts());
        }
        // Sending goes on also while another tab is shown.
        if let Some(session) = &self.session {
            let now = std::time::Instant::now();
            if let Some(bytes) = self.lines.tick(now) {
                let bytes = self.typing.line(&self.terminal, self.lines.vendor, bytes);
                self.typing.sent(&bytes);
                let _ = session.input.send(bytes);
                ui.ctx().request_repaint();
            }
            if let Some(deadline) = self.lines.deadline() {
                ui.ctx()
                    .request_repaint_after(deadline.saturating_duration_since(now));
            }
        }
    }

    /// A dialog of the remote screen waits for an answer.
    pub fn screen_asking(&self) -> bool {
        #[cfg(feature = "rdp")]
        let desktop = self.desktop.as_ref().is_some_and(|d| d.asking());
        #[cfg(not(feature = "rdp"))]
        let desktop = false;
        #[cfg(feature = "vnc")]
        let vnc = self.vnc.as_ref().is_some_and(|vnc| vnc.asking());
        #[cfg(not(feature = "vnc"))]
        let vnc = false;
        desktop || vnc
    }

    /// Let go of keys and buttons held on a remote screen.
    pub fn release_screen(&mut self) {
        #[cfg(feature = "vnc")]
        if let Some(vnc) = &mut self.vnc {
            vnc.release();
        }
        #[cfg(feature = "rdp")]
        if let Some(desktop) = &mut self.desktop {
            desktop.release();
        }
    }

    /// The remote screen takes the place of the terminal once it is open.
    /// Returns whether it did.
    fn screen_ui(&mut self, ui: &mut Ui, texts: &Texts) -> bool {
        #[cfg(feature = "vnc")]
        if let Some(vnc) = &mut self.vnc {
            if vnc.is_open() {
                let blocked = self.blocked || self.multi.blocked;
                let place = (self.pane, self.focused);
                vnc.ui(ui, texts, blocked, place, self.ended);
                return true;
            }
            // Before that the terminal shows the SSH login, with its questions
            // first.
            let blocked = self.blocked || self.multi.blocked || !self.focused;
            if !blocked && self.question.is_none() {
                vnc.ask(ui, texts);
            }
        }
        let _ = (ui, texts);
        false
    }

    /// Draw the tab where its pane is. `data` is the open vault, if any.
    pub(crate) fn show(&mut self, ui: &mut Ui, data: Option<&Data>) {
        #[cfg(feature = "rdp")]
        if !self.saved.dormant && self.desktop.is_some() {
            self.receive(ui);
            let texts = self.prefs.texts();
            let blocked = self.blocked || self.multi.blocked;
            let place = (self.pane, self.focused);
            if let Some(desktop) = &mut self.desktop {
                desktop.ui(ui, data, blocked, place, texts);
            }
            return;
        }
        let _ = data;
        self.ui(ui);
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        if !self.typing.holds_output() {
            self.receive(ui);
        }
        let texts = self.prefs.texts();
        if self.saved.dormant {
            CentralPanel::default().show_inside(ui, |ui| {
                ui.label(texts.not_connected);
                self.saved.asked |= ui.button(texts.connect).clicked();
            });
            return;
        }
        self.lines.focused = self.focused && !self.multi.blocked;
        self.terminal.set_theme(if ui.visuals().dark_mode {
            &termscreen::DARK
        } else {
            &termscreen::LIGHT
        });
        if !self.status.is_empty() {
            Panel::bottom(egui::Id::new(("status", self.pane)))
                .show_inside(ui, |ui| ui.label(&self.status));
        }
        if self.screen_ui(ui, texts) {
            return;
        }
        if self.search.is_some() {
            Panel::bottom(egui::Id::new(("search", self.pane)))
                .show_inside(ui, |ui| self.search_bar(ui, texts));
        }
        if self.lines.open {
            let live = self.session.is_some() && !self.ended;
            let line = Panel::bottom(egui::Id::new(("lines", self.pane)))
                .resizable(true)
                .default_size(180.0)
                .show_inside(ui, |ui| self.lines.ui(ui, live, texts))
                .inner;
            if let Some((id, bytes)) = line {
                self.repeat(Sent::Line(id, bytes.clone()));
                let bytes = self.typing.line(&self.terminal, self.lines.vendor, bytes);
                self.send_line(bytes);
            }
        }
        // Without an open vault there is nowhere to keep an exception.
        if self.can_remember && !self.offers.is_empty() {
            Panel::bottom(egui::Id::new(("offer", self.pane)))
                .show_inside(ui, |ui| self.offer_bar(ui, texts));
        }
        let frame = Frame::NONE.fill(view::color(self.terminal.theme().background));
        CentralPanel::default().frame(frame).show_inside(ui, |ui| {
            self.fit(ui);
            let cell = view::cell(ui);
            let response = ui.allocate_rect(ui.max_rect(), Sense::click_and_drag());
            let free = ui.memory(|m| m.focused().is_none());
            if response.clicked() || response.drag_started() || (free && self.focused) {
                response.request_focus();
            }
            ui.memory_mut(|m| {
                let keys = EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                };
                m.set_focus_lock_filter(response.id, keys);
            });
            self.pointer.has_keys = self.focused && response.has_focus();
            if self.question.is_none() && self.to_paste.is_none() {
                self.pointer.paste_asked |= mouse::handle(
                    ui,
                    &response,
                    &mut self.terminal,
                    cell,
                    &mut self.pointer.wheel,
                    self.prefs,
                );
            }
            let has_keys = self.pointer.has_keys && ui.input(|i| i.focused);
            view::draw(ui, &self.terminal, self.highlighter.as_ref(), has_keys);
        });
        // Only the focused pane asks and takes keys.
        if !self.focused || self.multi.blocked {
        } else if self.question.is_some() {
            self.ask(ui);
        } else if self.to_paste.is_some() {
            self.confirm_paste(ui);
        } else if self.screen_asking()
            || self.tunnels.asking()
            || self.files.as_ref().is_some_and(|files| files.asking())
        {
        } else if !self.blocked && (self.pointer.has_keys || self.search.is_some()) {
            // Not while a window of the program is in front: what is typed
            // there must not reach the server.
            self.keyboard(ui);
        }
    }

    /// Keys that belong to the program, then the rest to the session.
    fn keyboard(&mut self, ui: &Ui) {
        let (events, held) = ui.input(|i| (i.events.clone(), i.modifiers));
        let mut rest = Vec::with_capacity(events.len());
        for event in events {
            match event {
                UiEvent::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if key == Key::F && modifiers.ctrl && modifiers.shift => {
                    self.search.get_or_insert_default();
                }
                UiEvent::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if key == Key::L && modifiers.ctrl && modifiers.shift => {
                    self.lines.open = !self.lines.open;
                }
                UiEvent::Key {
                    key: key @ (Key::PageUp | Key::PageDown),
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.shift => {
                    let page = i32::try_from(self.terminal.rows()).unwrap_or(1);
                    let lines = if key == Key::PageUp { page } else { -page };
                    self.terminal.scroll(lines);
                }
                UiEvent::Copy if held.shift => {
                    if let Some(text) = self.terminal.selected_text() {
                        ui.ctx().copy_text(text);
                    }
                }
                // A paste that was asked for, or with Shift. Plain Ctrl+V is
                // a control character.
                UiEvent::Paste(text) if held.shift || self.pointer.paste_asked => {
                    self.pointer.paste_asked = false;
                    self.paste(text);
                }
                event => {
                    if matches!(event, UiEvent::Key { pressed: true, .. }) {
                        self.pointer.paste_asked = false;
                    }
                    rest.push(event);
                }
            }
        }
        // While searching, typing goes to the search bar.
        if self.search.is_some() {
            return;
        }
        let cursor_keys = self.terminal.application_cursor_keys();
        let bytes = self.typing.encode(&rest, held, cursor_keys);
        if !bytes.is_empty() {
            // Typing by hand and sending lines do not mix.
            self.lines.pause();
            self.send(bytes);
            self.repeat(Sent::Keys(rest, held));
        }
    }

    /// Keep what was sent for the other sessions of the group.
    pub(crate) fn repeat(&mut self, sent: Sent) {
        if !self.multi.group.is_empty() {
            self.multi.sent.push(sent);
        }
    }

    /// Send a whole command the program typed out. A pager would take its
    /// first letter, so leave the pager first: `q` does that everywhere.
    pub(crate) fn send_line(&mut self, bytes: Vec<u8>) {
        if bytes != b"\r"
            && at_pager(&self.terminal)
            && let Some(session) = &self.session
        {
            let _ = session.input.send(b"q".to_vec());
        }
        self.send(bytes);
    }

    pub(crate) fn send(&mut self, bytes: Vec<u8>) {
        if let Some(session) = &self.session {
            self.terminal.scroll_to_newest();
            self.typing.sent(&bytes);
            let _ = session.input.send(bytes);
        }
    }

    /// Paste at once when nothing in it presses Enter, otherwise show it
    /// first.
    pub fn paste(&mut self, text: String) {
        if text.contains(['\r', '\n']) {
            self.to_paste = Some(text);
        } else {
            let bytes = self.terminal.paste(&text);
            self.send(bytes);
            self.repeat(Sent::Paste(text));
        }
    }

    fn confirm_paste(&mut self, ui: &Ui) {
        let Some(text) = self.to_paste.take() else {
            return;
        };
        let mut decision = ui.input(|i| i.key_pressed(Key::Escape)).then_some(false);
        let lines = text.lines().count();
        let texts = self.prefs.texts();
        dialog(ui, texts.paste_title, |ui| {
            ui.label(fill(texts.paste_count, &[&lines.to_string()]));
            if !self.multi.group.is_empty() {
                let hosts = self.multi.group.join(", ");
                ui.label(egui::RichText::new(fill(texts.multi_also, &[&hosts])).strong());
            }
            // All of it, as what is not shown is sent as well.
            let height = ui.text_style_height(&egui::TextStyle::Monospace);
            ScrollArea::vertical()
                .max_height(240.0)
                .show_rows(ui, height, lines, |ui, shown| {
                    for line in text.lines().skip(shown.start).take(shown.len()) {
                        ui.add(egui::Label::new(egui::RichText::new(line).monospace()).extend());
                    }
                });
            ui.horizontal(|ui| {
                if ui.button(texts.cancel).clicked() {
                    decision = Some(false);
                }
                if ui.button(texts.paste).clicked() {
                    decision = Some(true);
                }
                if ui.button(texts.line_by_line).clicked() {
                    self.lines.load(&text);
                    decision = Some(false);
                }
            });
        });
        match decision {
            Some(true) => {
                let bytes = self.terminal.paste(&text);
                self.send(bytes);
                self.repeat(Sent::Paste(text));
            }
            Some(false) => {}
            None => self.to_paste = Some(text),
        }
    }

    /// One at a time: the first that was asked for.
    fn offer_bar(&mut self, ui: &mut Ui, texts: &Texts) {
        let Some(offer) = self.offers.first_mut() else {
            return;
        };
        match offer.ui(ui, texts) {
            Answer::Waiting => {}
            Answer::Dismissed => {
                self.offers.remove(0);
            }
            Answer::Add(exception) => {
                self.offers.remove(0);
                self.allowed = Some(exception);
            }
        }
    }

    fn search_bar(&mut self, ui: &mut Ui, texts: &Texts) {
        let Some(search) = &mut self.search else {
            return;
        };
        let mut close = self.focused && ui.input(|i| i.key_pressed(Key::Escape));
        let mut direction = None;
        ui.horizontal(|ui| {
            ui.label(texts.search);
            let field = ui.text_edit_singleline(&mut search.wanted);
            if field.changed() {
                search.nothing = false;
            }
            if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                // Enter goes back in time, Shift+Enter forward.
                direction = Some(!ui.input(|i| i.modifiers.shift));
            }
            if !close && self.focused {
                field.request_focus();
            }
            if ui.button(texts.older).clicked() {
                direction = Some(true);
            }
            if ui.button(texts.newer).clicked() {
                direction = Some(false);
            }
            close |= ui.button(texts.close).clicked();
            if search.nothing {
                ui.label(texts.not_found);
            }
        });
        if let Some(older) = direction {
            search.nothing = !self.terminal.search(&search.wanted, older);
        }
        if close {
            self.search = None;
        }
    }

    fn receive_events(&mut self, ui: &Ui) {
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
                    self.lines.output(&bytes);
                    self.typing.output(&bytes);
                    if let Some(log) = &mut self.log
                        && let Err(error) = log.write(&bytes)
                    {
                        // Say it once; the session goes on.
                        self.status = error;
                        self.log = None;
                    }
                    let reply = self.terminal.feed(&bytes);
                    if !reply.is_empty() {
                        let _ = session.input.send(reply);
                    }
                }
                Event::HostKey {
                    host,
                    fingerprint,
                    line,
                    answer,
                } => {
                    self.question = Some(Question::HostKey {
                        host,
                        fingerprint,
                        line,
                        answer,
                    });
                }
                Event::Command { command, answer } => {
                    self.question = Some(Question::Command { command, answer });
                }
                Event::Password { host, user, answer } => {
                    self.question = Some(Question::Password {
                        host,
                        user,
                        typed: String::new(),
                        remember: false,
                        answer,
                    });
                }
                Event::Remember(password) => self.remember_passwords.push(password),
                #[cfg(feature = "vnc")]
                Event::Vnc(message) => {
                    // A server that floods must not keep the frame going.
                    handled += PER_FRAME / 8;
                    self.vnc.get_or_insert_default().receive(ui, message);
                }
                Event::Passphrase { file, answer } => {
                    self.question = Some(Question::Passphrase {
                        file,
                        typed: String::new(),
                        answer,
                    });
                }
                Event::Encrypted(negotiated) => {
                    self.encryption = Some(negotiated);
                    // Every host on the way let us in: nothing left to allow.
                    self.offers.clear();
                }
                Event::NeedsException { host, algorithms } => {
                    self.offers.retain(|offer| offer.host() != host);
                    self.offers.extend(Offer::new(&host, &algorithms));
                }
                Event::Tunnels(link) => self.tunnels.connected(link),
                Event::Closed(reason) => {
                    self.tunnels.ended();
                    let stop = if reason.ends_with(['.', '!', '?']) {
                        ""
                    } else {
                        "."
                    };
                    let reason = format!("{reason}{stop}");
                    self.status = fill(self.prefs.texts().press_enter, &[&reason]);
                    self.question = None;
                    self.ended = true;
                    self.lines.disconnected();
                    self.typing.reset();
                    #[cfg(feature = "vnc")]
                    if let Some(vnc) = &mut self.vnc {
                        vnc.ended();
                    }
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

    fn ask(&mut self, ui: &Ui) {
        let Some(question) = self.question.take() else {
            return;
        };
        let cancelled = ui.input(|i| i.key_pressed(Key::Escape));
        let texts = self.prefs.texts();
        self.question = match question {
            Question::HostKey {
                host,
                fingerprint,
                line,
                answer,
            } => {
                let mut decision = cancelled.then_some(false);
                let mut keep = false;
                dialog(ui, texts.host_key_title, |ui| {
                    ui.label(fill(texts.host_key_is, &[&host]));
                    ui.monospace(&fingerprint);
                    ui.label(texts.host_key_compare);
                    ui.horizontal(|ui| {
                        // Refusing comes first; Enter does not accept.
                        if ui.button(texts.do_not_connect).clicked() {
                            decision = Some(false);
                        }
                        if ui.button(texts.trust_once).clicked() {
                            decision = Some(true);
                        }
                        if self.can_remember
                            && !line.is_empty()
                            && ui.button(texts.trust_remember).clicked()
                        {
                            decision = Some(true);
                            keep = true;
                        }
                    });
                });
                match decision {
                    Some(trust) => {
                        if keep {
                            self.remember.push(line);
                        }
                        let _ = answer.send(trust);
                        None
                    }
                    None => Some(Question::HostKey {
                        host,
                        fingerprint,
                        line,
                        answer,
                    }),
                }
            }
            Question::Command { command, answer } => {
                let mut decision = cancelled.then_some(false);
                dialog(ui, texts.command_title, |ui| {
                    ui.label(texts.command_wants);
                    ui.monospace(&command);
                    ui.horizontal(|ui| {
                        if ui.button(texts.do_not_run).clicked() {
                            decision = Some(false);
                        }
                        if ui.button(texts.run).clicked() {
                            decision = Some(true);
                        }
                    });
                });
                match decision {
                    Some(run) => {
                        let _ = answer.send(run);
                        None
                    }
                    None => Some(Question::Command { command, answer }),
                }
            }
            Question::Password {
                host,
                user,
                mut typed,
                mut remember,
                answer,
            } => {
                let mut done = false;
                let can_remember = self.can_remember;
                let mut cancel = cancelled;
                dialog(ui, texts.password_title, |ui| {
                    ui.label(fill(texts.password_for, &[&host, &user]));
                    let field = secret_field(ui, TextEdit::singleline(&mut typed));
                    if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        done = true;
                    } else if ui.memory(|m| m.focused().is_none()) {
                        field.request_focus();
                    }
                    if can_remember {
                        ui.checkbox(&mut remember, texts.remember_password);
                    }
                    ui.horizontal(|ui| {
                        cancel |= ui.button(texts.cancel).clicked();
                        done |= ui.button(texts.log_in).clicked();
                    });
                });
                if cancel {
                    None
                } else if done {
                    let _ = answer.send((typed, remember));
                    None
                } else {
                    Some(Question::Password {
                        host,
                        user,
                        typed,
                        remember,
                        answer,
                    })
                }
            }
            Question::Passphrase {
                file,
                mut typed,
                answer,
            } => {
                let mut done = false;
                let mut cancel = cancelled;
                dialog(ui, texts.passphrase_title, |ui| {
                    ui.label(&file);
                    let field = secret_field(ui, TextEdit::singleline(&mut typed));
                    if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        done = true;
                    } else {
                        field.request_focus();
                    }
                    ui.horizontal(|ui| {
                        cancel |= ui.button(texts.cancel).clicked();
                        done |= ui.button(texts.open).clicked();
                    });
                });
                if cancel {
                    None
                } else if done {
                    let _ = answer.send(typed);
                    None
                } else {
                    Some(Question::Passphrase {
                        file,
                        typed,
                        answer,
                    })
                }
            }
        };
    }
}

pub(crate) fn dialog(ui: &Ui, title: &str, contents: impl FnOnce(&mut Ui)) {
    Window::new(title)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ui.ctx(), contents);
}

/// A field with its visible name in front (`docs/ui.md`).
pub(crate) fn named(ui: &mut Ui, name: &str, field: impl egui::Widget) -> egui::Response {
    let label = ui.label(name);
    ui.add(field).labelled_by(label.id)
}

/// The last line of the screen asks to go on.
fn at_pager(terminal: &Terminal) -> bool {
    !terminal.alternate_screen()
        && terminal.cursor().is_some_and(|(_, row)| {
            let line = terminal.row_text(row).to_ascii_lowercase();
            ["---- more ----", "--more--", "---(more"]
                .iter()
                .any(|mark| line.contains(mark))
        })
}
