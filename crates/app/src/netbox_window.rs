//! Setting up NetBox and fetching when asked. The differences are decided on
//! in the screen every source uses; nothing enters the host list before.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{TextEdit, Ui, Window};
use netbox::{Error, Inventory};
use sync::{Change, State};
use zeroize::Zeroize;

use crate::file_picker::{Chooser, Want};
use crate::gate::secret_field;
use crate::lang::{Texts, fill};
use crate::netbox_select::Fetched;
use crate::netbox_select_ui;
use crate::netbox_source::{self, Failure, Token};
use crate::review::{Review, Verdict, host_items};
use crate::storage::Data;

/// The longest token the client takes; the field never grows past it, so that
/// no copies of it are left behind.
const MAX_TOKEN: usize = 512;

/// A fetch under way. Dropped, by closing the window, locking or wiping, it is
/// stopped.
struct Fetching {
    result: Receiver<Result<Inventory, Failure>>,
    stop: netbox::Stop,
}

impl Drop for Fetching {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

#[derive(Default)]
enum Step {
    #[default]
    Idle,
    Fetching(Fetching),
    /// What was fetched and what of it differs from the accepted list.
    Looking(Box<Looking>),
    Failed(Failure),
}

/// One fetch, looked at with the selection of the moment.
struct Looking {
    fetched: Fetched,
    /// The accepted list as reviewed; kept only when something is decided.
    state: State,
    changes: Vec<Change>,
    review: Review,
}

impl Looking {
    fn new(fetched: Fetched, data: &Data, texts: &Texts) -> Option<Self> {
        let mut state = data.netbox.accepted()?;
        let changes = state.review(&fetched.selected(&data.netbox.selection)?);
        let review = Review::new(host_items(&changes, texts), texts);
        Some(Self {
            fetched,
            state,
            changes,
            review,
        })
    }
}

#[derive(Default)]
pub struct NetboxWindow {
    pub open: bool,
    address: String,
    ca_file: String,
    token: String,
    choose_ca: Chooser,
    /// Whether the fields hold what is stored.
    loaded: bool,
    /// The address was changed without a new token.
    token_dropped: bool,
    step: Step,
    /// The part of the selection on screen.
    panel: netbox_select_ui::Panel,
}

impl Drop for NetboxWindow {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

impl NetboxWindow {
    /// Whether the server is still being read.
    pub fn fetching(&self) -> bool {
        matches!(self.step, Step::Fetching(_))
    }

    /// Returns true when the vault content changed.
    pub fn show(&mut self, ui: &Ui, data: &mut Data, texts: &Texts) -> bool {
        if !self.loaded {
            self.loaded = true;
            self.address.clone_from(&data.netbox.address);
            self.ca_file.clone_from(&data.netbox.ca_file);
        }
        let mut changed = self.receive(data, texts);
        let mut open = self.open;
        crate::detach::show(
            ui,
            "netbox",
            "NetBox",
            [700.0, 760.0],
            Window::new("NetBox")
                .collapsible(false)
                .default_width(620.0)
                .default_height(760.0),
            Some(&mut open),
            |ui| changed |= self.contents(ui, data, texts),
        );
        self.open = open;
        if !open {
            // Also forgets what was typed.
            *self = Self::default();
        }
        changed
    }

    fn receive(&mut self, data: &mut Data, texts: &Texts) -> bool {
        let Step::Fetching(Fetching { result, .. }) = &self.step else {
            return false;
        };
        let inventory = match result.try_recv() {
            Err(TryRecvError::Empty) => return false,
            // The thread ended without an answer.
            Err(TryRecvError::Disconnected) => Err(Failure::NetBox(Error::Protocol)),
            Ok(answer) => answer,
        };
        match inventory {
            Err(failure) => {
                self.step = Step::Failed(failure);
                false
            }
            Ok(inventory) => {
                let Some(looking) = Looking::new(Fetched::new(inventory), data, texts) else {
                    self.step = Step::Idle;
                    return false;
                };
                data.note("NetBox fetched");
                // Reviewing forgets rejections that no longer apply.
                keep(data, &looking.state);
                self.step = Step::Looking(Box::new(looking));
                true
            }
        }
    }

    fn contents(&mut self, ui: &mut Ui, data: &mut Data, texts: &Texts) -> bool {
        let mut changed = false;
        ui.label(texts.netbox_explain);
        let busy = self.fetching();
        egui::Grid::new("netbox").num_columns(2).show(ui, |ui| {
            let label = ui.label(texts.netbox_address);
            ui.add(TextEdit::singleline(&mut self.address).hint_text("https://netbox.example.com"))
                .labelled_by(label.id);
            ui.end_row();
            let label = ui.label(texts.netbox_token);
            // Room for the longest at once: growing would leave copies.
            if self.token.capacity() < MAX_TOKEN * 4 {
                self.token.reserve_exact(MAX_TOKEN * 4 - self.token.len());
            }
            let hint = if data.netbox.token.0.is_empty() {
                ""
            } else {
                texts.netbox_token_stored
            };
            let field = TextEdit::singleline(&mut self.token)
                .char_limit(MAX_TOKEN)
                .hint_text(hint);
            secret_field(ui, field).labelled_by(label.id);
            ui.end_row();
        });
        ui.horizontal(|ui| {
            self.choose_ca
                .field(ui, texts.netbox_ca, &mut self.ca_file, Want::File, texts);
        });
        let readable = data.netbox.accepted().is_some();
        ui.horizontal(|ui| {
            let complete = !self.address.trim().is_empty();
            if ui
                .add_enabled(!busy && complete, egui::Button::new(texts.netbox_save))
                .clicked()
            {
                changed |= self.save(data);
            }
            let saved = self.address.trim() == data.netbox.address
                && self.ca_file.trim() == data.netbox.ca_file
                && self.token.is_empty();
            let ready = !busy && saved && readable && !data.netbox.token.0.is_empty();
            if ui
                .add_enabled(ready, egui::Button::new(texts.netbox_fetch))
                .clicked()
            {
                self.fetch(ui, data);
            }
            let set_up = !data.netbox.address.is_empty();
            if ui
                .add_enabled(!busy && set_up, egui::Button::new(texts.netbox_forget))
                .clicked()
            {
                data.netbox = Default::default();
                data.note("NetBox forgotten");
                self.address.clear();
                self.ca_file.clear();
                self.token.zeroize();
                self.token_dropped = false;
                self.step = Step::Idle;
                changed = true;
            }
        });
        if self.token_dropped {
            ui.colored_label(ui.visuals().warn_fg_color, texts.netbox_token_again);
        }
        if !readable {
            ui.colored_label(ui.visuals().error_fg_color, texts.netbox_unreadable);
        }
        ui.separator();
        ui.label(fill(
            texts.netbox_accepted,
            &[&data.netbox.hosts().len().to_string()],
        ));
        let mut verdicts = None;
        let mut selection_changed = false;
        if !matches!(self.step, Step::Looking(_)) && !data.netbox.selection.is_empty() {
            changed |= netbox_select_ui::stored(ui, &mut data.netbox.selection, texts);
        }
        match &mut self.step {
            Step::Idle => {}
            Step::Fetching(_) => {
                ui.label(texts.netbox_fetching);
            }
            Step::Failed(failure) => {
                ui.colored_label(ui.visuals().error_fg_color, failed(failure, texts));
            }
            Step::Looking(looking) => {
                let skipped = looking.fetched.skipped();
                if skipped > 0 {
                    ui.weak(fill(texts.netbox_skipped, &[&skipped.to_string()]));
                }
                let shown =
                    self.panel
                        .show(ui, &mut data.netbox.selection, &looking.fetched, texts);
                selection_changed = shown.changed;
                changed |= shown.store;
                let outside = looking.fetched.outside(&looking.changes);
                if outside > 0 {
                    ui.weak(fill(texts.netbox_outside, &[&outside.to_string()]));
                }
                verdicts = looking.review.show(ui, texts);
            }
        }
        if selection_changed {
            self.look_again(data, texts);
        }
        if let Some(verdicts) = verdicts {
            changed |= self.apply(data, &verdicts, texts);
        }
        changed
    }

    /// The same fetch with another selection; nothing is read again.
    fn look_again(&mut self, data: &Data, texts: &Texts) {
        self.step = match std::mem::take(&mut self.step) {
            Step::Looking(looking) => Looking::new(looking.fetched, data, texts)
                .map_or(Step::Idle, |looking| Step::Looking(Box::new(looking))),
            other => other,
        };
    }

    /// A token belongs to the address it was entered for: another address does
    /// not get it.
    fn save(&mut self, data: &mut Data) -> bool {
        let address = self.address.trim().to_owned();
        let moved = address != data.netbox.address;
        self.token_dropped = false;
        if !self.token.is_empty() {
            // Moved, not copied; the old one is wiped when dropped.
            data.netbox.token = Token(std::mem::take(&mut self.token));
        } else if moved && !data.netbox.token.0.is_empty() {
            data.netbox.token = Token::default();
            self.token_dropped = true;
        }
        data.netbox.address = address;
        data.netbox.ca_file = self.ca_file.trim().to_owned();
        self.address.clone_from(&data.netbox.address);
        self.ca_file.clone_from(&data.netbox.ca_file);
        self.step = Step::Idle;
        data.note("NetBox settings saved");
        true
    }

    fn fetch(&mut self, ui: &Ui, data: &Data) {
        let stop = netbox::Stop::default();
        let client = match netbox_source::client(&data.netbox) {
            Ok(client) => client.stopped_by(stop.clone()),
            Err(failure) => {
                self.step = Step::Failed(failure);
                return;
            }
        };
        let ca_file = data.netbox.ca_file.clone();
        let (answer, result) = channel();
        let context = ui.ctx().clone();
        let started = std::thread::Builder::new()
            .name("netbox".to_owned())
            .spawn(move || {
                // Nobody listens any more when the window was closed.
                let _ = answer.send(netbox_source::fetch(client, &ca_file));
                context.request_repaint();
            });
        self.step = match started {
            Ok(_) => Step::Fetching(Fetching { result, stop }),
            Err(error) => Step::Failed(Failure::NetBox(Error::Unreachable(error.kind()))),
        };
    }

    /// Take the decisions over into the vault.
    fn apply(&mut self, data: &mut Data, verdicts: &[Verdict], texts: &Texts) -> bool {
        let Step::Looking(looking) = &mut self.step else {
            return false;
        };
        let Looking {
            state: reviewed,
            changes,
            review,
            ..
        } = looking.as_mut();
        let mut state = reviewed.clone();
        let mut decided = vec![false; changes.len()];
        let (mut accepted, mut rejected) = (0, 0);
        for verdict in verdicts {
            let Some(change) = changes.get(verdict.index) else {
                continue;
            };
            let done = if verdict.accept {
                state.accept(change).map(|()| accepted += 1)
            } else {
                state.reject(change).map(|()| rejected += 1)
            };
            if done.is_err() {
                // What is on screen no longer fits: nothing is kept.
                self.step = Step::Idle;
                return false;
            }
            decided[verdict.index] = true;
        }
        if !keep(data, &state) {
            self.step = Step::Failed(Failure::NetBox(Error::TooLarge));
            return false;
        }
        data.note(format!(
            "NetBox: {accepted} changes accepted, {rejected} rejected"
        ));
        let mut decided = decided.into_iter();
        changes.retain(|_| !decided.next().unwrap_or_default());
        *review = Review::new(host_items(changes, texts), texts);
        *reviewed = state;
        true
    }
}

/// False when it is too large to store; what was stored then stays.
fn keep(data: &mut Data, state: &State) -> bool {
    let text = state.to_toml();
    let fits = text.is_ok();
    if let Ok(text) = text {
        data.netbox.state = text;
    }
    fits
}

fn failed(failure: &Failure, texts: &Texts) -> String {
    let Failure::NetBox(error) = failure else {
        return texts.netbox_err_ca.to_owned();
    };
    let text = match error {
        Error::Address => texts.netbox_err_address,
        Error::Token => texts.netbox_err_token,
        Error::Certificate => texts.netbox_err_ca,
        Error::Tls(why) => return fill(texts.netbox_err_tls, &[why]),
        Error::Unreachable(kind) => {
            return fill(texts.netbox_err_unreachable, &[&kind.to_string()]);
        }
        Error::Timeout => texts.netbox_err_timeout,
        Error::Denied => texts.netbox_err_denied,
        Error::Redirect => texts.netbox_err_redirect,
        Error::Status(code) => return fill(texts.netbox_err_status, &[&code.to_string()]),
        Error::TooLarge => texts.netbox_err_large,
        Error::Protocol => texts.netbox_err_protocol,
        Error::Changed => texts.netbox_err_changed,
    };
    text.to_owned()
}
