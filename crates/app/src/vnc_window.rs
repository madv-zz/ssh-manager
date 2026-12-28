//! The pane of a VNC tab: the remote picture, and the mouse, keys and clipboard
//! going back. The server's clipboard only reaches this computer on a click,
//! and this computer's only reaches the server on a click.

use egui::{
    Color32, Event as UiEvent, EventFilter, Key, Modifiers, Panel, PointerButton, Pos2, Rect,
    RichText, Sense, TextEdit, TextureHandle, TextureOptions, Ui, Vec2, ViewportCommand, pos2,
    vec2,
};
use tokio::sync::{mpsc, oneshot};
use vnc::keys;
use zeroize::{Zeroize, Zeroizing};

use crate::gate::secret_field;
use crate::lang::{Texts, fill};
use crate::vnc_session::{Frame, Input, Message, TILE};
use crate::window::dialog;

const WARNING: Color32 = Color32::from_rgb(0xb0, 0x20, 0x20);
/// Points of scrolling for one notch of the remote wheel.
const NOTCH: f32 = 40.0;
/// The most notches sent in one frame.
const MAX_NOTCHES: u32 = 8;
/// Frames within which the asked clipboard has to arrive.
const PASTE_WAIT: u64 = 3;

enum Question {
    Direct {
        host: String,
        answer: oneshot::Sender<bool>,
    },
    Password {
        host: String,
        typed: Zeroizing<String>,
        answer: oneshot::Sender<Zeroizing<String>>,
    },
}

/// What is held down on the server.
#[derive(Default)]
struct Held {
    keys: Vec<(Key, u32)>,
    /// Control, Shift, Alt.
    modifiers: [bool; 3],
    buttons: u8,
    at: (u16, u16),
    wheel: Vec2,
}

#[derive(Default)]
pub struct VncPane {
    input: Option<mpsc::UnboundedSender<Input>>,
    question: Option<Question>,
    direct: bool,
    password: bool,
    width: usize,
    height: usize,
    tiles: Vec<Option<TextureHandle>>,
    held: Held,
    /// Text the server put on its clipboard, not yet on this computer's.
    clipboard: Option<String>,
    /// The pass in which the button to send the clipboard was clicked; the
    /// text comes from the window system just after.
    paste_asked: Option<u64>,
    /// Where the picture was last drawn.
    area: Option<Rect>,
    note: Option<fn(&Texts) -> &'static str>,
}

fn send(input: Option<&mpsc::UnboundedSender<Input>>, what: Input) {
    if let Some(input) = input {
        // A session that ended no longer listens.
        let _ = input.send(what);
    }
}

impl VncPane {
    /// Logged in: the picture replaces the terminal.
    pub fn is_open(&self) -> bool {
        self.input.is_some()
    }

    /// A dialog of this pane is open.
    pub fn asking(&self) -> bool {
        self.question.is_some()
    }

    /// The size of the remote screen.
    pub fn screen_size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// Where the picture was drawn last, in points of the window.
    pub fn area(&self) -> Option<Rect> {
        self.area
    }

    pub fn receive(&mut self, ui: &Ui, message: Message) {
        match message {
            Message::ConfirmDirect { host, answer } => {
                self.question = Some(Question::Direct { host, answer });
            }
            Message::Password { host, answer } => {
                self.question = Some(Question::Password {
                    host,
                    typed: Zeroizing::default(),
                    answer,
                });
            }
            Message::Open {
                input,
                direct,
                password,
            } => {
                self.input = Some(input);
                self.direct = direct;
                self.password = password;
            }
            Message::Frame(frame) => self.take(ui, frame),
            Message::Clipboard(Some(text)) => {
                self.clipboard = Some(text);
                self.note = Some(|t| t.vnc_clipboard_waiting);
            }
            Message::Clipboard(None) => self.note = Some(|t| t.vnc_too_large),
            Message::NotSent => self.note = Some(|t| t.vnc_clipboard_chars),
        }
    }

    fn take(&mut self, ui: &Ui, frame: Frame) {
        let columns = frame.width.div_ceil(TILE);
        if (frame.width, frame.height) != (self.width, self.height) {
            (self.width, self.height) = (frame.width, frame.height);
            self.tiles = vec![None; columns * frame.height.div_ceil(TILE)];
        }
        for (column, row, image) in frame.tiles {
            let Some(tile) = self.tiles.get_mut(row * columns + column) else {
                continue;
            };
            match tile {
                Some(texture) => texture.set(image, TextureOptions::LINEAR),
                None => {
                    let name = format!("vnc {column} {row}");
                    *tile = Some(ui.ctx().load_texture(name, image, TextureOptions::LINEAR));
                }
            }
        }
        // Dropping this asks for the next picture.
        drop(frame.taken);
        ui.ctx().request_repaint();
    }

    /// The session is over: the last picture stays, nothing more is sent.
    pub fn ended(&mut self) {
        self.question = None;
        self.held = Held::default();
        self.paste_asked = None;
    }

    /// Let go of everything held on the server: the tab is hidden, locked or
    /// covered by a dialog. A half-typed password is dropped.
    pub fn release(&mut self) {
        let input = self.input.as_ref();
        for (_, keysym) in self.held.keys.drain(..) {
            send(
                input,
                Input::Key {
                    keysym,
                    down: false,
                },
            );
        }
        self.modifiers(Modifiers::NONE);
        if self.held.buttons != 0 {
            self.held.buttons = 0;
            self.pointer();
        }
        self.paste_asked = None;
        if let Some(Question::Password { typed, .. }) = &mut self.question {
            typed.zeroize();
        }
    }

    fn key(&self, keysym: u32, down: bool) {
        send(self.input.as_ref(), Input::Key { keysym, down });
    }

    fn tap(&self, keysym: u32) {
        self.key(keysym, true);
        self.key(keysym, false);
    }

    fn pointer(&self) {
        let (x, y) = self.held.at;
        let buttons = self.held.buttons;
        send(self.input.as_ref(), Input::Pointer { x, y, buttons });
    }

    /// Press or let go of Control, Shift and Alt to match `wanted`.
    fn modifiers(&mut self, wanted: Modifiers) {
        let wanted = [wanted.ctrl, wanted.shift, wanted.alt];
        for (at, keysym) in [keys::CONTROL, keys::SHIFT, keys::ALT]
            .into_iter()
            .enumerate()
        {
            if self.held.modifiers[at] != wanted[at] {
                self.held.modifiers[at] = wanted[at];
                self.key(keysym, wanted[at]);
            }
        }
    }

    /// Draw the pane. `blocked` while something else wants the user's input.
    /// Only the focused pane takes the keyboard and sends input.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        texts: &Texts,
        blocked: bool,
        (pane, focused): (usize, bool),
        ended: bool,
    ) {
        let id = egui::Id::new(("vnc", pane));
        Panel::top(id).show_inside(ui, |ui| self.bar(ui, texts, ended));
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::BLACK))
            .show_inside(ui, |ui| {
                let space = ui.max_rect();
                let response = ui.allocate_rect(space, Sense::click_and_drag());
                let free = ui.memory(|m| m.focused().is_none());
                if focused && (response.clicked() || response.drag_started() || free) {
                    response.request_focus();
                }
                ui.memory_mut(|m| {
                    let filter = EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    };
                    m.set_focus_lock_filter(response.id, filter);
                });
                let area = self.fit(space);
                self.area = area;
                let blocked = blocked
                    || !focused
                    || ended
                    || self.question.is_some()
                    || egui::Popup::is_any_open(ui.ctx());
                if blocked {
                    self.release();
                } else if let Some(area) = area {
                    self.mouse(ui, &response, area);
                    self.clipboard_out(ui);
                    if response.has_focus() {
                        self.keyboard(ui);
                    } else {
                        for (_, keysym) in std::mem::take(&mut self.held.keys) {
                            self.key(keysym, false);
                        }
                        self.modifiers(Modifiers::NONE);
                    }
                }
                if let Some(area) = area {
                    self.draw(ui, area);
                }
            });
    }

    fn bar(&mut self, ui: &mut Ui, texts: &Texts, ended: bool) {
        ui.horizontal_wrapped(|ui| {
            let warn = |ui: &mut Ui, text: &str| {
                let text = RichText::new(text).color(Color32::WHITE);
                ui.label(text.background_color(WARNING));
            };
            if self.direct {
                warn(ui, texts.vnc_unencrypted);
            } else {
                ui.label(texts.vnc_tunnelled);
            }
            if self.password {
                warn(ui, texts.vnc_weak_password);
            }
            ui.separator();
            let send = egui::Button::new(texts.vnc_send_clipboard);
            if ui.add_enabled(!ended, send).clicked() {
                self.paste_asked = Some(ui.ctx().cumulative_pass_nr());
                ui.ctx().send_viewport_cmd(ViewportCommand::RequestPaste);
            }
            let copy = egui::Button::new(texts.vnc_copy_clipboard);
            if ui.add_enabled(self.clipboard.is_some(), copy).clicked()
                && let Some(text) = self.clipboard.take()
            {
                ui.ctx().copy_text(text);
                self.note = None;
            }
            if let Some(note) = self.note {
                ui.label(note(texts));
            }
        });
    }

    /// The picture, as large as fits without enlarging it, in the middle.
    fn fit(&self, space: Rect) -> Option<Rect> {
        #[allow(clippy::cast_precision_loss, reason = "at most 65535")]
        let size = vec2(self.width as f32, self.height as f32);
        if size.x < 1.0 || size.y < 1.0 {
            return None;
        }
        let scale = (space.width() / size.x)
            .min(space.height() / size.y)
            .min(1.0);
        Some(Rect::from_center_size(space.center(), size * scale))
    }

    fn draw(&self, ui: &Ui, area: Rect) {
        #[allow(clippy::cast_precision_loss, reason = "at most 65535")]
        let scale = area.width() / self.width as f32;
        let columns = self.width.div_ceil(TILE);
        for (index, texture) in self.tiles.iter().enumerate() {
            let Some(texture) = texture else { continue };
            #[allow(clippy::cast_precision_loss, reason = "at most 65535")]
            let corner = vec2(
                (index % columns * TILE) as f32,
                (index / columns * TILE) as f32,
            );
            let tile = Rect::from_min_size(area.min + corner * scale, texture.size_vec2() * scale);
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter()
                .image(texture.id(), tile, whole, Color32::WHITE);
        }
    }

    /// The pixel of the remote screen under a point, moved onto the screen.
    fn pixel(&self, position: Pos2, area: Rect) -> (u16, u16) {
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to the size of the screen"
        )]
        let at = |offset: f32, shown: f32, size: usize| {
            let size = size as f32;
            (offset / shown * size).clamp(0.0, size - 1.0) as u16
        };
        (
            at(position.x - area.min.x, area.width(), self.width),
            at(position.y - area.min.y, area.height(), self.height),
        )
    }

    fn mouse(&mut self, ui: &Ui, response: &egui::Response, area: Rect) {
        // Nothing of another window that lies over the picture.
        let over = |position: Pos2| {
            area.contains(position)
                && ui
                    .ctx()
                    .layer_id_at(position)
                    .is_none_or(|layer| layer == response.layer_id)
        };
        for event in ui.input(|i| i.events.clone()) {
            match event {
                UiEvent::PointerMoved(position) if self.held.buttons != 0 || over(position) => {
                    let at = self.pixel(position, area);
                    if at != self.held.at {
                        self.held.at = at;
                        self.pointer();
                    }
                }
                UiEvent::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } => {
                    let bit = match button {
                        PointerButton::Primary => keys::BUTTON_LEFT,
                        PointerButton::Middle => keys::BUTTON_MIDDLE,
                        PointerButton::Secondary => keys::BUTTON_RIGHT,
                        _ => continue,
                    };
                    // A press starts on the picture; a release counts anywhere.
                    if pressed && over(pos) {
                        self.held.buttons |= bit;
                    } else if !pressed && self.held.buttons & bit != 0 {
                        self.held.buttons &= !bit;
                    } else {
                        continue;
                    }
                    self.held.at = self.pixel(pos, area);
                    self.pointer();
                }
                UiEvent::PointerGone | UiEvent::WindowFocused(false) => self.release(),
                _ => {}
            }
        }
        if response.hovered() {
            self.held.wheel += ui.input(egui::InputState::smooth_scroll_delta);
            let wheel = self.held.wheel;
            self.held.wheel.x = self.notches(wheel.x, keys::WHEEL_LEFT, keys::WHEEL_RIGHT);
            self.held.wheel.y = self.notches(wheel.y, keys::WHEEL_UP, keys::WHEEL_DOWN);
        }
    }

    /// Send the whole notches of `amount`; what is left is returned.
    fn notches(&mut self, mut amount: f32, positive: u8, negative: u8) -> f32 {
        let mut sent = 0;
        while amount.abs() >= NOTCH && sent < MAX_NOTCHES {
            let button = if amount > 0.0 { positive } else { negative };
            self.held.buttons |= button;
            self.pointer();
            self.held.buttons &= !button;
            self.pointer();
            amount -= NOTCH.copysign(amount);
            sent += 1;
        }
        amount % NOTCH
    }

    /// This computer's clipboard, only after the button asked for it.
    fn clipboard_out(&mut self, ui: &Ui) {
        let Some(asked) = self.paste_asked else {
            return;
        };
        // An empty clipboard gives nothing; a later paste is not for this.
        if ui.ctx().cumulative_pass_nr() > asked + PASTE_WAIT {
            self.paste_asked = None;
            return;
        }
        let pasted = ui.input(|i| {
            i.events.iter().find_map(|event| match event {
                UiEvent::Paste(text) => Some(text.clone()),
                _ => None,
            })
        });
        if let Some(text) = pasted {
            self.paste_asked = None;
            if text.len() > vnc::MAX_CLIPBOARD {
                self.note = Some(|t| t.vnc_too_large);
            } else {
                self.note = None;
                send(self.input.as_ref(), Input::Clipboard(text));
            }
            // It was for the button, not a key press.
            ui.input_mut(|i| i.events.retain(|e| !matches!(e, UiEvent::Paste(_))));
        }
    }

    fn keyboard(&mut self, ui: &Ui) {
        let (events, now) = ui.input(|i| (i.events.clone(), i.modifiers));
        for event in events {
            match event {
                UiEvent::Text(text) => {
                    // AltGr shows as Control with Alt and types a character.
                    if now.ctrl && now.alt {
                        self.modifiers(Modifiers {
                            shift: now.shift,
                            ..Modifiers::NONE
                        });
                    } else {
                        self.modifiers(now);
                    }
                    for keysym in text.chars().filter_map(keys::from_char) {
                        self.tap(keysym);
                    }
                }
                UiEvent::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } => {
                    if pressed {
                        // Without Control a printable key comes as text.
                        let keysym =
                            special(key).or_else(|| modifiers.ctrl.then(|| printed(key)).flatten());
                        let Some(keysym) = keysym else { continue };
                        self.modifiers(modifiers);
                        if !self.held.keys.iter().any(|(held, _)| *held == key) {
                            self.held.keys.push((key, keysym));
                        }
                        self.key(keysym, true);
                    } else if let Some(at) = self.held.keys.iter().position(|(k, _)| *k == key) {
                        let (_, keysym) = self.held.keys.remove(at);
                        self.key(keysym, false);
                    }
                }
                // The window library turns Control with C, X or V into these.
                // They are keys for the server; no clipboard goes with them.
                UiEvent::Copy => self.shortcut('c', now),
                UiEvent::Cut => self.shortcut('x', now),
                UiEvent::Paste(_) => self.shortcut('v', now),
                UiEvent::WindowFocused(false) => self.release(),
                _ => {}
            }
        }
        self.modifiers(now);
    }

    fn shortcut(&mut self, letter: char, now: Modifiers) {
        self.modifiers(Modifiers { ctrl: true, ..now });
        if let Some(keysym) = keys::from_char(letter) {
            self.tap(keysym);
        }
    }

    /// The dialog of this pane, if one is open.
    pub fn ask(&mut self, ui: &Ui, texts: &Texts) {
        let Some(question) = self.question.take() else {
            return;
        };
        let cancelled = ui.input(|i| i.key_pressed(Key::Escape));
        self.question = match question {
            Question::Direct { host, answer } => {
                let mut decision = cancelled.then_some(false);
                dialog(ui, texts.vnc_direct_title, |ui| {
                    ui.label(fill(texts.vnc_direct_explain, &[&host]));
                    ui.horizontal(|ui| {
                        // Refusing comes first; Enter does not accept.
                        if ui.button(texts.do_not_connect).clicked() {
                            decision = Some(false);
                        }
                        if ui.button(texts.vnc_direct_connect).clicked() {
                            decision = Some(true);
                        }
                    });
                });
                match decision {
                    Some(go) => {
                        let _ = answer.send(go);
                        None
                    }
                    None => Some(Question::Direct { host, answer }),
                }
            }
            Question::Password {
                host,
                mut typed,
                answer,
            } => {
                let mut done = false;
                let mut give_up = cancelled;
                dialog(ui, texts.password_title, |ui| {
                    ui.label(fill(texts.vnc_password_for, &[&host]));
                    ui.label(texts.vnc_weak_password);
                    let field = secret_field(ui, TextEdit::singleline(&mut *typed));
                    if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        done = true;
                    } else if ui.memory(|m| m.focused().is_none()) {
                        field.request_focus();
                    }
                    ui.horizontal(|ui| {
                        give_up |= ui.button(texts.cancel).clicked();
                        done |= ui.button(texts.log_in).clicked();
                    });
                });
                if give_up {
                    None
                } else if done {
                    let _ = answer.send(typed);
                    None
                } else {
                    Some(Question::Password {
                        host,
                        typed,
                        answer,
                    })
                }
            }
        };
    }
}

/// Keys that type no text.
fn special(key: Key) -> Option<u32> {
    Some(match key {
        Key::Enter => keys::RETURN,
        Key::Tab => keys::TAB,
        Key::Backspace => keys::BACKSPACE,
        Key::Escape => keys::ESCAPE,
        Key::ArrowUp => keys::UP,
        Key::ArrowDown => keys::DOWN,
        Key::ArrowLeft => keys::LEFT,
        Key::ArrowRight => keys::RIGHT,
        Key::Home => keys::HOME,
        Key::End => keys::END,
        Key::PageUp => keys::PAGE_UP,
        Key::PageDown => keys::PAGE_DOWN,
        Key::Insert => keys::INSERT,
        Key::Delete => keys::DELETE,
        other => {
            let number = other.name().strip_prefix('F')?.parse().ok()?;
            keys::function(number)?
        }
    })
}

/// The character of a key, for combinations with Control.
fn printed(key: Key) -> Option<u32> {
    let character = match key {
        Key::Space => ' ',
        Key::Minus => '-',
        Key::Equals => '=',
        Key::Plus => '+',
        Key::Slash => '/',
        Key::Backslash => '\\',
        Key::OpenBracket => '[',
        Key::CloseBracket => ']',
        Key::Comma => ',',
        Key::Period => '.',
        Key::Semicolon => ';',
        Key::Quote => '\'',
        Key::Backtick => '`',
        // Letters and digits are named by their one character.
        other => {
            let mut name = other.name().chars();
            match (name.next(), name.next()) {
                (Some(c), None) if c.is_ascii_alphanumeric() => c.to_ascii_lowercase(),
                _ => return None,
            }
        }
    };
    keys::from_char(character)
}
