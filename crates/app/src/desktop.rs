//! A Remote Desktop tab: the login, the certificate question and the picture.
//!
//! A target is `rdp://host` or `rdp://host:port`. The password comes from the
//! vault (an entry whose hosts begin with `rdp://`) or is typed. NTLM is only
//! used with an exception for the host that has a reason and has not ended.
//! Input is sent only while the picture has the keyboard and no dialog or
//! lock screen is up; the clipboard is shared only when ticked.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use egui::{
    Color32, ColorImage, Event as UiEvent, EventFilter, Key, MouseWheelUnit, PointerButton, Pos2,
    Rect, Response, Sense, TextEdit, TextureHandle, TextureOptions, Ui, Vec2,
};
use rdp::{Error, Fingerprint, Input, MouseButton, Ntlm};
use tokio::sync::oneshot;
use zeroize::{Zeroize, Zeroizing};

use crate::cli::Target;
use crate::date;
use crate::desktop_keys::{self, ALT, CONTROL, DELETE, SHIFT};
use crate::desktop_link::{Command, Link, Login, MAX_SHOWN, Report};
use crate::gate::secret_field;
use crate::lang::{Texts, fill};
use crate::remote::{self, RDP as PREFIX, normal};
use crate::resolve::names;
use crate::storage::{Certificate, Data, Exception, StoredPassword};
use crate::window::dialog;
use crate::window::named;

const PORT: u16 = 3389;
/// A new window size is asked for once it stood still this long.
const SETTLED: Duration = Duration::from_millis(400);
/// Points of smooth scrolling that make one notch of the wheel.
const NOTCH: f32 = 50.0;

/// The certificate question that waits for the user.
struct Question {
    seen: Fingerprint,
    answer: oneshot::Sender<bool>,
}

enum Stage {
    Login,
    Connecting,
    Connected,
    Ended,
}

pub struct Desktop {
    host: String,
    port: u16,
    tag: String,
    stage: Stage,
    user: String,
    typed: String,
    /// Share the text clipboard; off unless ticked.
    pub clipboard: bool,
    remember: bool,
    link: Option<Link>,
    question: Option<Question>,
    /// Why it ended, or what is wrong with the login.
    status: String,
    texture: Option<TextureHandle>,
    /// Counts the changes of the picture.
    version: u16,
    /// To be written to the vault by the window.
    pin_to_keep: Option<String>,
    pub(crate) notes: Vec<String>,
    password_to_keep: Option<StoredPassword>,
    /// Keys of the remote that are down, to be released.
    down: HashSet<(u8, bool)>,
    buttons: u8,
    modifiers: (bool, bool, bool),
    /// The frame in which the picture was last drawn.
    drawn: u64,
    wheel: Vec2,
    /// The size last asked for, and the size wanted since when.
    size: (u16, u16),
    wanted: Option<((u16, u16), Instant)>,
    focus_asked: bool,
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.typed.zeroize();
    }
}

/// Whether the target is a Remote Desktop one.
pub fn is_address(host: &str) -> bool {
    host.starts_with(PREFIX)
}

/// Host and port of `rdp://host[:port]`; an IPv6 address with a port is in
/// square brackets.
fn address(text: &str) -> Option<(String, Option<u16>)> {
    let (host, port) = remote::host_port(text.strip_prefix(PREFIX)?)?;
    Some((host.to_owned(), port))
}

/// Whether a remembered `host:port` is this server, however it was written.
fn same_server(stored: &str, host: &str, port: u16) -> bool {
    stored
        .rsplit_once(':')
        .is_some_and(|(name, number)| number.parse() == Ok(port) && normal(name) == normal(host))
}

/// The certificate remembered for this server. An error when what was
/// remembered cannot be read or does not agree with itself: then nothing may
/// be trusted as if it were new.
fn pinned(list: &[Certificate], host: &str, port: u16) -> Result<Option<Fingerprint>, ()> {
    let mut pin = None;
    for certificate in list.iter().filter(|c| same_server(&c.host, host, port)) {
        let read: Fingerprint = certificate.fingerprint.parse().map_err(|_| ())?;
        if pin.is_some_and(|pin| pin != read) {
            return Err(());
        }
        pin = Some(read);
    }
    Ok(pin)
}

/// The exception that allows NTLM for this host today.
fn ntlm_exception<'a>(list: &'a [Exception], host: &str, tag: &str) -> Option<&'a Exception> {
    let today = date::date(date::now());
    list.iter()
        .find(|e| e.until >= today && !e.reason.trim().is_empty() && names(&e.hosts, host, tag))
}

/// A password of the vault meant for this Remote Desktop host: only patterns
/// that begin with `rdp://` count, so that a password for SSH never goes to a
/// Windows server.
fn stored<'a>(data: &'a Data, host: &str, user: &str) -> Option<&'a StoredPassword> {
    let wanted = normal(host);
    data.passwords.iter().find(|p| {
        // Exclusions count with and without the prefix; what includes a host
        // only with it.
        let patterns: Vec<String> = p
            .hosts
            .split([' ', ','])
            .filter_map(|pattern| match pattern.strip_prefix('!') {
                Some(out) => {
                    let out = out.strip_prefix(PREFIX).unwrap_or(out);
                    Some(format!("!{}", normal(out)))
                }
                None => pattern.strip_prefix(PREFIX).map(normal),
            })
            .collect();
        (p.user.is_empty() || p.user == user) && names(&patterns.join(" "), &wanted, "")
    })
}

impl Desktop {
    /// `None` for a target that is not a Remote Desktop one.
    pub fn of(target: &Target, tag: &str) -> Option<Self> {
        if !is_address(&target.host) {
            return None;
        }
        let (host, port) = address(&target.host).unwrap_or_default();
        Some(Self {
            port: target.port.or(port).unwrap_or(PORT),
            host,
            tag: tag.to_owned(),
            stage: Stage::Login,
            user: target.user.clone().unwrap_or_default(),
            typed: String::new(),
            clipboard: false,
            remember: false,
            link: None,
            question: None,
            status: String::new(),
            texture: None,
            version: 0,
            pin_to_keep: None,
            notes: Vec::new(),
            password_to_keep: None,
            down: HashSet::new(),
            buttons: 0,
            modifiers: (false, false, false),
            drawn: 0,
            wheel: Vec2::ZERO,
            size: (0, 0),
            wanted: None,
            focus_asked: false,
        })
    }

    /// Show the login again after the end. Nothing typed is repeated.
    pub fn restart(&mut self) {
        self.forget();
        self.link = None;
        self.stage = Stage::Login;
        self.status.clear();
        self.texture = None;
        self.focus_asked = false;
    }

    /// Wipe what was typed and not used yet; the vault is being locked.
    pub fn forget(&mut self) {
        self.release();
        // Nothing of the server reaches the clipboard from here on.
        self.drawn = 0;
        self.typed.zeroize();
        self.password_to_keep = None;
    }

    pub fn ended(&self) -> bool {
        matches!(self.stage, Stage::Ended)
    }

    /// A question waits for an answer.
    pub fn asking(&self) -> bool {
        self.question.is_some()
    }

    fn holding(&self) -> bool {
        !self.down.is_empty() || self.buttons != 0 || self.modifiers != (false, false, false)
    }

    fn send(&self, command: Command) {
        if let Some(link) = &self.link {
            let _ = link.commands.send(command);
        }
    }

    pub(crate) fn release(&mut self) {
        if self.holding() {
            self.down.clear();
            self.buttons = 0;
            self.modifiers = (false, false, false);
            self.send(Command::ReleaseAll);
        }
    }

    /// Handle what the connection sent. Also for tabs that are not shown and
    /// behind the lock screen, where nothing reaches the clipboard.
    pub fn receive(&mut self, ui: &Ui, texts: &Texts) {
        // Not drawn lately: another tab or the lock screen is up.
        if self.holding() {
            if ui.ctx().cumulative_frame_nr() > self.drawn + 1 {
                self.release();
            } else {
                ui.ctx().request_repaint_after(SETTLED);
            }
        }
        let shown = ui.ctx().cumulative_frame_nr() <= self.drawn + 1;
        loop {
            let Some(Ok(report)) = self.link.as_ref().map(|l| l.reports.try_recv()) else {
                break;
            };
            match report {
                Report::Certificate { seen, answer } => {
                    self.question = Some(Question { seen, answer });
                }
                Report::Connected => {
                    self.stage = Stage::Connected;
                }
                Report::Clipboard(text) => {
                    if self.clipboard && shown {
                        ui.ctx().copy_text(text.as_str().to_owned());
                    }
                }
                Report::Closed(error) => {
                    let reason = match error {
                        None => texts.session_ended.to_owned(),
                        Some(Error::CertificateChanged(seen)) => fill(
                            texts.desktop_certificate_changed,
                            &[&self.host, &seen.to_string()],
                        ),
                        Some(error) => explain(&error, texts),
                    };
                    self.status = fill(texts.press_enter, &[&reason]);
                    self.question = None;
                    self.password_to_keep = None;
                    self.down.clear();
                    self.buttons = 0;
                    self.modifiers = (false, false, false);
                    self.stage = Stage::Ended;
                    self.link = None;
                }
            }
        }
    }

    /// What has to be written to the vault. A password only after it worked.
    pub(crate) fn store(&mut self, data: &mut Data) -> (bool, Option<StoredPassword>) {
        let mut changed = !self.notes.is_empty();
        for note in self.notes.drain(..) {
            data.note(note);
        }
        if let Some(fingerprint) = self.pin_to_keep.take() {
            let host = format!("{}:{}", normal(&self.host), self.port);
            data.certificates
                .retain(|c| !same_server(&c.host, &self.host, self.port));
            data.note(format!("certificate remembered: {host} {fingerprint}"));
            data.certificates.push(Certificate { host, fingerprint });
            changed = true;
        }
        let password = matches!(self.stage, Stage::Connected)
            .then(|| self.password_to_keep.take())
            .flatten();
        (changed, password)
    }

    /// Draw the tab in its pane. `data` is the open vault, if any; `blocked`
    /// when a dialog of the program is up. Only the focused pane takes input
    /// and asks.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        data: Option<&Data>,
        blocked: bool,
        (pane, focused): (usize, bool),
        texts: &Texts,
    ) {
        self.drawn = ui.ctx().cumulative_frame_nr();
        if !self.status.is_empty() {
            egui::Panel::bottom(egui::Id::new(("status", pane)))
                .show_inside(ui, |ui| ui.label(&self.status));
        }
        if matches!(self.stage, Stage::Connected) {
            let id = egui::Id::new(("desktop", pane));
            egui::Panel::top(id).show_inside(ui, |ui| self.bar(ui, blocked, texts));
        }
        egui::CentralPanel::default().show_inside(ui, |ui| match self.stage {
            Stage::Login => self.login(ui, data, blocked || !focused, texts),
            Stage::Connecting => {
                ui.label(fill(texts.desktop_connecting, &[&self.host]));
                ui.spinner();
            }
            Stage::Connected => self.picture(ui, blocked || !focused),
            Stage::Ended => {}
        });
        if self.question.is_some() {
            self.release();
            if focused {
                self.ask(ui, data.is_some(), texts);
            }
        }
    }

    fn login(&mut self, ui: &mut Ui, data: Option<&Data>, blocked: bool, texts: &Texts) {
        let area = ui.available_size();
        if self.host.is_empty() {
            ui.label(texts.desktop_address);
            return;
        }
        ui.strong(fill(texts.desktop_title, &[&self.host]));
        let mut go = false;
        let enter = |response: &Response, ui: &Ui| {
            response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
        };
        ui.horizontal(|ui| {
            let field = TextEdit::singleline(&mut self.user).hint_text("DOMAIN\\user");
            let field = named(ui, texts.desktop_user, field);
            go |= enter(&field, ui);
        });
        let from_vault = data.and_then(|data| stored(data, &self.host, &self.user));
        ui.horizontal(|ui| {
            ui.label(texts.password_title);
            let hint = if from_vault.is_some() {
                texts.desktop_from_vault
            } else {
                ""
            };
            let field = secret_field(ui, TextEdit::singleline(&mut self.typed).hint_text(hint));
            go |= enter(&field, ui);
            if !self.focus_asked && !blocked {
                field.request_focus();
                self.focus_asked = true;
            }
        });
        if data.is_some() {
            ui.checkbox(&mut self.remember, texts.remember_password);
        }
        ui.checkbox(&mut self.clipboard, texts.desktop_clipboard);
        let exception = data.and_then(|d| ntlm_exception(&d.ntlm, &self.host, &self.tag));
        match exception {
            Some(exception) => ui.colored_label(
                ui.visuals().warn_fg_color,
                fill(
                    texts.desktop_ntlm_allowed,
                    &[&exception.until, &exception.reason],
                ),
            ),
            None => ui.label(texts.desktop_ntlm_off),
        };
        go |= ui.button(texts.desktop_connect).clicked();
        if !go || blocked {
            return;
        }
        let password = if self.typed.is_empty() {
            from_vault.map(|p| Zeroizing::new(p.password.to_string()))
        } else {
            Some(Zeroizing::new(self.typed.clone()))
        };
        let (Some(password), false) = (password, self.user.trim().is_empty()) else {
            texts.desktop_incomplete.clone_into(&mut self.status);
            return;
        };
        let remembered = data.map_or(&[][..], |d| &d.certificates);
        let Ok(pin) = pinned(remembered, &self.host, self.port) else {
            texts.desktop_pin_unreadable.clone_into(&mut self.status);
            return;
        };
        if let Some(exception) = exception {
            self.notes.push(format!(
                "NTLM allowed for {PREFIX}{} until {}: {}",
                self.host, exception.until, exception.reason
            ));
        }
        self.password_to_keep = (self.remember && !self.typed.is_empty()).then(|| StoredPassword {
            port: None,
            hosts: format!("{PREFIX}{}", self.host),
            user: self.user.trim().to_owned(),
            password: self.typed.clone().into(),
        });
        self.typed.zeroize();
        let max_side = ui.input(|i| i.max_texture_side).min(usize::from(MAX_SHOWN));
        let max_side = u16::try_from(max_side).unwrap_or(MAX_SHOWN);
        self.size = pixels(area, ui.ctx().pixels_per_point(), max_side);
        let wake = ui.ctx().clone();
        self.link = Some(Link::start(
            Login {
                host: self.host.clone(),
                port: self.port,
                user: self.user.trim().to_owned(),
                password,
                pin,
                ntlm: if exception.is_some() {
                    Ntlm::Allow
                } else {
                    Ntlm::Forbid
                },
                width: self.size.0,
                height: self.size.1,
                clipboard: self.clipboard,
                max_side,
            },
            move || wake.request_repaint(),
        ));
        self.status.clear();
        self.stage = Stage::Connecting;
    }

    fn ask(&mut self, ui: &Ui, can_remember: bool, texts: &Texts) {
        let Some(question) = self.question.take() else {
            return;
        };
        let mut decision = ui.input(|i| i.key_pressed(Key::Escape)).then_some(false);
        let mut keep = false;
        dialog(ui, texts.desktop_certificate_title, |ui| {
            ui.label(fill(texts.desktop_certificate_is, &[&self.host]));
            ui.monospace(question.seen.to_string());
            ui.label(texts.host_key_compare);
            ui.horizontal(|ui| {
                // Refusing comes first; Enter does not accept.
                if ui.button(texts.do_not_connect).clicked() {
                    decision = Some(false);
                }
                if ui.button(texts.trust_once).clicked() {
                    decision = Some(true);
                }
                if can_remember && ui.button(texts.trust_remember).clicked() {
                    decision = Some(true);
                    keep = true;
                }
            });
        });
        match decision {
            Some(trust) => {
                if keep {
                    self.pin_to_keep = Some(question.seen.to_string());
                }
                let _ = question.answer.send(trust);
                ui.ctx().request_repaint();
            }
            None => self.question = Some(question),
        }
    }

    fn bar(&mut self, ui: &mut Ui, blocked: bool, texts: &Texts) {
        ui.horizontal(|ui| {
            if ui.button("Ctrl+Alt+Del").clicked() && !blocked {
                let keys = [CONTROL, ALT, DELETE];
                let mut inputs: Vec<Input> = keys.iter().map(|&k| Input::KeyDown(k)).collect();
                inputs.extend(keys.iter().rev().map(|&k| Input::KeyUp(k)));
                self.send(Command::Input(inputs));
            }
            ui.label(if self.clipboard {
                texts.desktop_clipboard_on
            } else {
                texts.desktop_clipboard_off
            });
        });
    }

    /// Take over what changed in the remote picture.
    fn update_texture(&mut self, ui: &Ui) {
        let Some(link) = &self.link else { return };
        let Ok(mut screen) = link.screen.lock() else {
            return;
        };
        if screen.width == 0 || screen.height == 0 {
            return;
        }
        let options = TextureOptions::LINEAR;
        if std::mem::take(&mut screen.new_size) || self.texture.is_none() {
            let size = [screen.width, screen.height];
            let image = ColorImage::from_rgba_premultiplied(size, &screen.pixels);
            screen.changed = None;
            self.version = self.version.wrapping_add(1);
            self.texture = Some(ui.ctx().load_texture("desktop", image, options));
        } else if let Some([left, top, right, bottom]) = screen.changed.take()
            && let Some(texture) = &mut self.texture
        {
            let mut part = Vec::with_capacity((right - left) * (bottom - top) * 4);
            for row in top..bottom {
                let start = (row * screen.width + left) * 4;
                part.extend_from_slice(&screen.pixels[start..start + (right - left) * 4]);
            }
            let image = ColorImage::from_rgba_premultiplied([right - left, bottom - top], &part);
            texture.set_partial([left, top], image, options);
            self.version = self.version.wrapping_add(1);
        }
    }

    fn picture(&mut self, ui: &mut Ui, blocked: bool) {
        self.update_texture(ui);
        let area = ui.available_rect_before_wrap();
        self.follow_size(ui, area.size());
        let Some(texture) = &self.texture else { return };
        let [width, height] = texture.size();
        // One remote pixel on one of this screen, smaller when it must.
        let full = Vec2::new(width as f32, height as f32) / ui.ctx().pixels_per_point();
        let scale = (area.width() / full.x).min(area.height() / full.y).min(1.0);
        let shown = Rect::from_min_size(area.min, full * scale);
        // The renderer keeps what it drew for a shape that did not change, also
        // when the texture did. A difference far below one pixel tells it.
        let nudge = f32::from(self.version % 64) * f32::EPSILON;
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0 - nudge, 1.0));
        ui.painter().image(texture.id(), shown, uv, Color32::WHITE);
        let response = ui.allocate_rect(shown, Sense::click_and_drag());
        let blocked = blocked || self.question.is_some() || egui::Popup::is_any_open(ui.ctx());
        if !blocked {
            let free = ui.memory(|m| m.focused().is_none());
            if response.clicked() || response.drag_started() || free {
                response.request_focus();
            }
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
        if blocked || !ui.input(|i| i.focused) {
            self.release();
            return;
        }
        let size = (
            u16::try_from(width).unwrap_or(MAX_SHOWN),
            u16::try_from(height).unwrap_or(MAX_SHOWN),
        );
        self.forward(ui, &response, shown, size);
    }

    /// Ask the server for the size of the window once it stands still.
    fn follow_size(&mut self, ui: &Ui, area: Vec2) {
        let max = ui.input(|i| i.max_texture_side).min(usize::from(MAX_SHOWN));
        let max = u16::try_from(max).unwrap_or(MAX_SHOWN);
        let size = pixels(area, ui.ctx().pixels_per_point(), max);
        if size == self.size {
            self.wanted = None;
            return;
        }
        match self.wanted {
            Some((wanted, since)) if wanted == size => {
                if since.elapsed() >= SETTLED {
                    self.size = size;
                    self.wanted = None;
                    self.send(Command::Resize(size.0, size.1));
                }
            }
            _ => self.wanted = Some((size, Instant::now())),
        }
        ui.ctx().request_repaint_after(SETTLED);
    }

    /// Keyboard and mouse to the server. Keys only while the picture has the
    /// keyboard, the mouse only when nothing lies over it.
    fn forward(&mut self, ui: &Ui, response: &Response, shown: Rect, size: (u16, u16)) {
        let keyboard = response.has_focus();
        let pointer = response.contains_pointer() || response.is_pointer_button_down_on();
        let (events, held) = ui.input(|i| (i.events.clone(), i.modifiers));
        let at = |pos: Pos2| {
            let x = (pos.x - shown.min.x) / shown.width() * f32::from(size.0);
            let y = (pos.y - shown.min.y) / shown.height() * f32::from(size.1);
            // `as` keeps a float inside the range of the integer.
            Input::MouseMove {
                x: (x as u16).min(size.0.saturating_sub(1)),
                y: (y as u16).min(size.1.saturating_sub(1)),
            }
        };
        let mut out = Vec::new();
        if keyboard {
            self.sync_modifiers((held.ctrl, held.shift, held.alt), &mut out);
        }
        for event in events {
            match event {
                UiEvent::PointerMoved(pos) if pointer => out.push(at(pos)),
                UiEvent::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } => {
                    let (button, bit) = match button {
                        PointerButton::Primary => (MouseButton::Left, 1),
                        PointerButton::Secondary => (MouseButton::Right, 2),
                        PointerButton::Middle => (MouseButton::Middle, 4),
                        PointerButton::Extra1 => (MouseButton::Back, 8),
                        PointerButton::Extra2 => (MouseButton::Forward, 16),
                    };
                    if pressed && pointer && shown.contains(pos) {
                        self.buttons |= bit;
                        out.push(at(pos));
                        out.push(Input::MouseDown(button));
                    } else if !pressed && self.buttons & bit != 0 {
                        self.buttons &= !bit;
                        out.push(at(pos));
                        out.push(Input::MouseUp(button));
                    }
                }
                UiEvent::MouseWheel { unit, delta, .. } if pointer => {
                    let notches = match unit {
                        MouseWheelUnit::Point => delta / NOTCH,
                        MouseWheelUnit::Line | MouseWheelUnit::Page => delta,
                    };
                    self.wheel += notches * 120.0;
                    for (vertical, units) in [(true, self.wheel.y), (false, self.wheel.x)] {
                        let units = units.clamp(-240.0, 240.0) as i16;
                        if units != 0 {
                            // Left is positive here, right is positive there.
                            let units = if vertical { units } else { -units };
                            out.push(Input::Wheel { vertical, units });
                        }
                    }
                    self.wheel = Vec2::new(self.wheel.x.fract(), self.wheel.y.fract());
                }
                UiEvent::Key {
                    key,
                    physical_key,
                    pressed,
                    ..
                } if keyboard => {
                    let chord = held.ctrl || held.alt;
                    if pressed && !chord && desktop_keys::types_text(key) {
                        continue;
                    }
                    let physical = physical_key.unwrap_or(key);
                    let Some(code) = desktop_keys::scancode(physical) else {
                        continue;
                    };
                    let id = (code.code, code.extended);
                    if pressed {
                        self.down.insert(id);
                        out.push(Input::KeyDown(code));
                    } else if self.down.remove(&id) {
                        out.push(Input::KeyUp(code));
                    }
                }
                UiEvent::Text(text) | UiEvent::Ime(egui::ImeEvent::Commit(text)) if keyboard => {
                    // AltGr arrives as Control and Alt: they would turn the
                    // character into a shortcut.
                    if held.ctrl && held.alt {
                        self.sync_modifiers((false, held.shift, false), &mut out);
                    }
                    for c in text.chars().filter(|c| !c.is_control()) {
                        out.push(Input::CharDown(c));
                        out.push(Input::CharUp(c));
                    }
                }
                // The window system turns these chords into events of their own.
                UiEvent::Copy if keyboard => chord(desktop_keys::scancode(Key::C), &mut out),
                UiEvent::Cut if keyboard => chord(desktop_keys::scancode(Key::X), &mut out),
                UiEvent::Paste(text) if keyboard => {
                    let mut keys = Vec::new();
                    chord(desktop_keys::scancode(Key::V), &mut keys);
                    if self.clipboard {
                        self.send(Command::Input(std::mem::take(&mut out)));
                        self.send(Command::Paste(Zeroizing::new(text), keys));
                    } else {
                        out.append(&mut keys);
                    }
                }
                _ => {}
            }
        }
        if !out.is_empty() {
            self.send(Command::Input(out));
        }
    }

    fn sync_modifiers(&mut self, now: (bool, bool, bool), out: &mut Vec<Input>) {
        let before = self.modifiers;
        for (was, is, key) in [
            (before.0, now.0, CONTROL),
            (before.1, now.1, SHIFT),
            (before.2, now.2, ALT),
        ] {
            if was != is {
                out.push(if is {
                    Input::KeyDown(key)
                } else {
                    Input::KeyUp(key)
                });
            }
        }
        self.modifiers = now;
    }
}

/// One key, pressed and let go; Control is already down.
fn chord(key: Option<rdp::Key>, out: &mut Vec<Input>) {
    if let Some(key) = key {
        out.push(Input::KeyDown(key));
        out.push(Input::KeyUp(key));
    }
}

/// The remote screen that fills this much of the window.
fn pixels(area: Vec2, per_point: f32, max: u16) -> (u16, u16) {
    let side = |points: f32| ((points * per_point) as u16).clamp(rdp::MIN_SIDE, max);
    // The protocol allows only even widths.
    (side(area.x) & !1, side(area.y))
}

fn explain(error: &Error, texts: &Texts) -> String {
    match error {
        Error::Address => texts.desktop_address.to_owned(),
        Error::Unreachable(kind) => fill(texts.connection_failed, &[&kind.to_string()]),
        Error::Timeout => texts.timeout.to_owned(),
        Error::Tls => texts.desktop_tls.to_owned(),
        Error::Fingerprint | Error::UnknownCertificate(_) | Error::CertificateChanged(_) => {
            texts.desktop_certificate_refused.to_owned()
        }
        Error::NlaRequired => texts.desktop_nla.to_owned(),
        Error::Login => texts.desktop_login.to_owned(),
        Error::NtlmForbidden => texts.desktop_kerberos.to_owned(),
        Error::Protocol => texts.desktop_protocol.to_owned(),
        Error::ScreenSize => texts.desktop_screen.to_owned(),
        Error::Closed => texts.connection_lost.to_owned(),
    }
}

/// The remembered certificates, for the vault window: removing one is the only
/// way to be asked about a new one. Returns what to write in the audit log.
pub(crate) fn remembered_certificates(
    ui: &mut Ui,
    list: &[Certificate],
    asked: &mut Option<(usize, String)>,
    texts: &Texts,
) {
    ui.collapsing(texts.desktop_certificates, |ui| {
        for (index, certificate) in list.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(&certificate.host)
                    .on_hover_text(&certificate.fingerprint);
                if ui.small_button(texts.delete).clicked() {
                    *asked = Some((index, certificate.host.clone()));
                }
            });
        }
    });
}

/// The exceptions that allow NTLM, for the vault window. Returns what to write
/// in the audit log when one was added.
pub(crate) fn ntlm_exceptions(
    ui: &mut Ui,
    list: &mut Vec<Exception>,
    new: &mut Exception,
    asked: &mut Option<(usize, String)>,
    texts: &Texts,
) -> Option<String> {
    let today = date::date(date::now());
    let mut note = None;
    // Folded away: most users have no Windows server without Kerberos.
    ui.collapsing(texts.desktop_ntlm_exceptions, |ui| {
        for (index, exception) in list.iter().enumerate() {
            ui.horizontal(|ui| {
                let Exception {
                    hosts,
                    reason,
                    until,
                    ..
                } = exception;
                ui.label(format!("{hosts}  {until}  {reason}"));
                if *until < today {
                    ui.colored_label(ui.visuals().warn_fg_color, texts.expired);
                }
                if ui.small_button(texts.delete).clicked() {
                    *asked = Some((index, hosts.clone()));
                }
            });
        }
        // Name and field stay on one row.
        egui::Grid::new("new ntlm").num_columns(2).show(ui, |ui| {
            let field = |text| TextEdit::singleline(text).desired_width(140.0);
            named(ui, texts.desktop_ntlm_hosts, field(&mut new.hosts));
            ui.end_row();
            named(ui, texts.desktop_ntlm_reason, field(&mut new.reason));
            ui.end_row();
            named(ui, texts.desktop_ntlm_until, field(&mut new.until));
            ui.end_row();
        });
        ui.horizontal(|ui| {
            let complete = !new.hosts.trim().is_empty()
                && !new.reason.trim().is_empty()
                && date::is_date(&new.until)
                && new.until >= today;
            if ui
                .add_enabled(complete, egui::Button::new(texts.desktop_ntlm_add))
                .clicked()
            {
                let added = std::mem::take(new);
                note = Some(format!(
                    "NTLM exception added for {} until {}: {}",
                    added.hosts, added.until, added.reason
                ));
                list.push(added);
            }
        });
    });
    note
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_addresses() {
        assert_eq!(address("rdp://win"), Some(("win".into(), None)));
        assert_eq!(address("rdp://win:3390/"), Some(("win".into(), Some(3390))));
        assert_eq!(
            address("rdp://2001:db8::1"),
            Some(("2001:db8::1".into(), None))
        );
        assert_eq!(
            address("rdp://[2001:db8::1]:3390"),
            Some(("2001:db8::1".into(), Some(3390)))
        );
        for bad in ["rdp://", "rdp://win:0", "rdp://win:x", "win", "rdp://[::1"] {
            assert_eq!(address(bad), None, "{bad}");
        }
    }

    #[test]
    fn ntlm_needs_an_exception_that_names_the_host_and_has_not_ended() {
        let exception = |hosts: &str, reason: &str, until: &str| Exception {
            hosts: hosts.to_owned(),
            reason: reason.to_owned(),
            until: until.to_owned(),
            ..Default::default()
        };
        let allowed = |list: &[Exception]| ntlm_exception(list, "win.lab", "").is_some();
        assert!(!allowed(&[]));
        assert!(allowed(&[exception(
            "*.lab",
            "local account",
            "2999-01-01"
        )]));
        assert!(!allowed(&[exception(
            "*.lab",
            "local account",
            "2001-01-01"
        )]));
        assert!(!allowed(&[exception(
            "other",
            "local account",
            "2999-01-01"
        )]));
        assert!(!allowed(&[exception("*.lab", " ", "2999-01-01")]));
    }

    #[test]
    fn one_server_however_it_is_written() {
        for (stored, host) in [
            ("Win.Lab.:3389", "win.lab"),
            ("2001:0DB8:0:0::1:3389", "2001:db8::1"),
        ] {
            assert!(same_server(stored, host, 3389), "{stored}");
        }
        assert!(!same_server("win.lab:3390", "win.lab", 3389));
        assert!(!same_server("win.lab:3389", "win.labs", 3389));
    }

    /// Passwords are made here: none in the repository.
    #[test]
    fn only_a_password_meant_for_remote_desktop_is_used() {
        let mut data = Data::default();
        let add = |data: &mut Data, hosts: &str| {
            data.passwords.push(StoredPassword {
                port: None,
                hosts: hosts.to_owned(),
                user: String::new(),
                password: format!("made-{}", date::now()).into(),
            });
        };
        add(&mut data, "* *.lab win.lab");
        assert!(stored(&data, "win.lab", "admin").is_none());
        add(&mut data, "rdp://*.lab");
        assert!(stored(&data, "win.lab", "admin").is_some());
        assert!(stored(&data, "win.example", "admin").is_none());

        // An exclusion counts, written with or without the prefix.
        for hosts in [
            "rdp://*.lab !rdp://dc.lab",
            "rdp://*.lab,!dc.lab",
            "rdp://*.lab !DC.lab.",
        ] {
            data.passwords.clear();
            add(&mut data, hosts);
            assert!(stored(&data, "win.lab", "admin").is_some(), "{hosts}");
            assert!(stored(&data, "dc.lab", "admin").is_none(), "{hosts}");
            assert!(stored(&data, "DC.lab.", "admin").is_none(), "{hosts}");
        }
    }

    #[test]
    fn an_exception_is_added_only_with_a_reason_and_a_date_to_come() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;

        for (reason, until, added) in [
            ("local account", "2999-01-01", true),
            ("", "2999-01-01", false),
            ("local account", "2001-01-01", false),
        ] {
            let draft = Exception {
                hosts: "win".to_owned(),
                reason: reason.to_owned(),
                until: until.to_owned(),
                ..Default::default()
            };
            let mut harness = Harness::new_ui_state(
                |ui, (list, draft, notes): &mut (Vec<Exception>, Exception, Vec<String>)| {
                    let texts = &crate::lang::ENGLISH;
                    notes.extend(ntlm_exceptions(ui, list, draft, &mut None, texts));
                },
                (Vec::new(), draft, Vec::new()),
            );
            harness.get_by_label_contains("Exceptions for NTLM").click();
            harness.run();
            harness.get_by_label("Allow NTLM").click();
            harness.run();
            let (list, _, notes) = harness.state();
            assert_eq!(
                (list.len(), notes.len()),
                (usize::from(added), usize::from(added))
            );
        }
    }
}
