//! Choosing a file of another program, looking at what would be taken over,
//! and only then storing it in the vault. Files are read on a thread of their
//! own, so that the window keeps responding.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{Label, RichText, ScrollArea, TextEdit, Ui, Window};
use import::Dropped;

use crate::imported::{self, Failure, Found, Preview, SavedHost, Why};
use crate::lang::{Texts, fill};
use crate::putty_local;
use crate::resolve::Environment;
use crate::sidebar::HostEntry;
use crate::storage::Data;

#[derive(Default)]
enum State {
    #[default]
    Choosing,
    Reading(Receiver<Result<Found, Failure>>),
    Looking(Preview, Vec<Row>),
    Failed(Failure),
    Stored(usize),
}

/// One line of the preview; an index into its hosts or skipped entries.
#[derive(Clone, Copy)]
enum Row {
    Host(usize),
    Lost(usize),
    Key(usize),
    Skipped(usize),
}

#[derive(Default)]
pub struct ImportWindow {
    pub open: bool,
    path: String,
    state: State,
    /// Where the user's own files are; `None` for this user.
    environment: Option<Environment>,
}

impl ImportWindow {
    /// The file or folder to read.
    pub fn set_path(&mut self, path: &str) {
        path.clone_into(&mut self.path);
    }

    /// Look in other places than those of this user.
    pub fn set_environment(&mut self, environment: Environment) {
        self.environment = Some(environment);
    }

    /// Whether a file is still being read.
    pub fn reading(&self) -> bool {
        matches!(self.state, State::Reading(_))
    }

    /// `known` are the hosts that do not come from an import. Returns true when
    /// hosts were added.
    pub fn show(&mut self, ui: &Ui, data: &mut Data, known: &[HostEntry], texts: &Texts) -> bool {
        self.receive(data, known);
        let mut open = self.open;
        let mut added = false;
        Window::new(texts.import_title)
            .open(&mut open)
            .collapsible(false)
            .default_width(560.0)
            .show(ui.ctx(), |ui| added = self.contents(ui, data, texts));
        self.open = open;
        if !open {
            self.state = State::Choosing;
        }
        added
    }

    fn receive(&mut self, data: &Data, known: &[HostEntry]) {
        let State::Reading(result) = &self.state else {
            return;
        };
        self.state = match result.try_recv() {
            Err(TryRecvError::Empty) => return,
            // The thread ended without an answer.
            Err(TryRecvError::Disconnected) => State::Failed(Failure::Unreadable),
            Ok(Err(failure)) => State::Failed(failure),
            Ok(Ok(found)) => {
                let names = known.iter().map(|h| h.name.as_str());
                let preview = imported::preview(found, names, &data.imported);
                let rows = rows(&preview);
                State::Looking(preview, rows)
            }
        };
    }

    /// Read `path`, or what `PuTTY` has on this computer when there is none.
    fn read(&mut self, ui: &Ui, path: Option<PathBuf>) {
        let environment = self
            .environment
            .clone()
            .unwrap_or_else(Environment::of_this_user);
        let (answer, result) = channel();
        let context = ui.ctx().clone();
        let started = std::thread::Builder::new()
            .name("import".to_owned())
            .spawn(move || {
                // Nobody listens any more when the window was closed.
                let read = match path {
                    Some(path) => imported::read(&path),
                    None => putty_local::read(&environment),
                };
                let _ = answer.send(read);
                context.request_repaint();
            });
        self.state = match started {
            Ok(_) => State::Reading(result),
            Err(_) => State::Failed(Failure::Unreadable),
        };
    }

    fn contents(&mut self, ui: &mut Ui, data: &mut Data, texts: &Texts) -> bool {
        ui.label(texts.import_explain);
        let busy = self.reading();
        let mut wanted = None;
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut self.path).hint_text(texts.import_path));
            let ready = !busy && !self.path.trim().is_empty();
            if ui
                .add_enabled(ready, egui::Button::new(texts.import_read))
                .clicked()
            {
                wanted = Some(Some(PathBuf::from(self.path.trim())));
            }
        });
        if ui
            .add_enabled(!busy, egui::Button::new(texts.import_local))
            .clicked()
        {
            wanted = Some(None);
        }
        if let Some(path) = wanted {
            self.read(ui, path);
        }
        let mut store = false;
        let mut cancel = false;
        match &self.state {
            State::Choosing => {}
            State::Reading(_) => {
                ui.label(texts.import_reading);
            }
            State::Failed(failure) => {
                ui.colored_label(ui.visuals().error_fg_color, failed(*failure, texts));
            }
            State::Stored(count) => {
                ui.label(fill(texts.import_stored, &[&count.to_string()]));
            }
            State::Looking(preview, rows) => {
                show_preview(ui, preview, rows, texts);
                ui.horizontal(|ui| {
                    let count = preview.hosts.len();
                    let label = fill(texts.import_store, &[&count.to_string()]);
                    store = ui
                        .add_enabled(count > 0, egui::Button::new(label))
                        .clicked();
                    cancel = ui.button(texts.cancel).clicked();
                });
            }
        }
        if cancel {
            self.state = State::Choosing;
        }
        if !store {
            return false;
        }
        let State::Looking(preview, _) = std::mem::take(&mut self.state) else {
            return false;
        };
        let count = preview.hosts.len();
        let hosts = preview.hosts.into_iter().map(|p| p.host);
        data.imported.extend(hosts.collect::<Vec<SavedHost>>());
        data.note(format!("hosts imported: {count}"));
        self.state = State::Stored(count);
        true
    }
}

fn rows(preview: &Preview) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut order: Vec<(usize, &imported::Planned)> = preview.hosts.iter().enumerate().collect();
    // What loses settings is seen first.
    order.sort_by_key(|(_, planned)| planned.dropped.is_empty());
    for (index, planned) in order {
        rows.push(Row::Host(index));
        if !planned.dropped.is_empty() {
            rows.push(Row::Lost(index));
        }
        if !planned.host.key.is_empty() {
            rows.push(Row::Key(index));
        }
    }
    rows.extend((0..preview.skipped.len()).map(Row::Skipped));
    rows
}

fn show_preview(ui: &mut Ui, preview: &Preview, rows: &[Row], texts: &Texts) {
    let losing = preview.hosts.iter().filter(|p| !p.dropped.is_empty());
    ui.strong(fill(
        texts.import_summary,
        &[
            &preview.hosts.len().to_string(),
            &preview.skipped.len().to_string(),
        ],
    ));
    let losing = losing.count();
    if losing > 0 {
        let warning = fill(texts.import_losing, &[&losing.to_string()]);
        ui.colored_label(ui.visuals().warn_fg_color, warning);
    }
    let height = ui.text_style_height(&egui::TextStyle::Body);
    // Only the visible lines are built, so a large file costs little.
    ScrollArea::vertical()
        .max_height(300.0)
        .auto_shrink([false, true])
        .show_rows(ui, height, rows.len(), |ui, visible| {
            for row in &rows[visible] {
                let text = match *row {
                    Row::Host(index) => {
                        let host = &preview.hosts[index].host;
                        let user = host
                            .user
                            .as_ref()
                            .map_or_else(String::new, |u| format!("{u}@"));
                        let port = host.port.map_or_else(String::new, |p| format!(" : {p}"));
                        RichText::new(format!("{}  —  {user}{}{port}", host.name, host.address))
                    }
                    Row::Lost(index) => {
                        let lost: Vec<&str> = preview.hosts[index]
                            .dropped
                            .iter()
                            .map(|&d| setting(d, texts))
                            .collect();
                        RichText::new(fill(texts.import_lost, &[&lost.join(", ")]))
                            .color(ui.visuals().warn_fg_color)
                    }
                    Row::Key(index) => {
                        RichText::new(fill(texts.import_key, &[&preview.hosts[index].host.key]))
                            .weak()
                    }
                    Row::Skipped(index) => {
                        let (name, why) = &preview.skipped[index];
                        let why = reason(*why, texts);
                        RichText::new(fill(texts.import_skipped, &[name, why])).weak()
                    }
                };
                let full = text.text().to_owned();
                ui.add(Label::new(text).truncate()).on_hover_text(full);
            }
        });
}

fn setting(dropped: Dropped, texts: &Texts) -> &'static str {
    match dropped {
        Dropped::Proxy => texts.import_proxy,
        Dropped::JumpHost => texts.import_jump,
        Dropped::Forwarding => texts.import_forwarding,
        Dropped::Command => texts.import_command,
        Dropped::Key => texts.import_bad_key,
    }
}

fn reason(why: Why, texts: &Texts) -> &'static str {
    match why {
        Why::Unsupported => texts.import_unsupported,
        Why::Invalid => texts.import_invalid,
        Why::NameTaken => texts.import_name_taken,
        Why::Full => texts.import_full,
        Why::UnknownFormat => texts.import_unknown,
        Why::TooLarge => texts.import_too_large,
        Why::Unreadable => texts.key_file_unreadable,
        Why::Link => texts.import_link,
        Why::TooDeep => texts.import_too_deep,
    }
}

fn failed(failure: Failure, texts: &Texts) -> &'static str {
    match failure {
        Failure::Unreadable => texts.key_file_unreadable,
        Failure::TooLarge => texts.import_too_large,
        Failure::TooMany => texts.import_too_many,
        Failure::UnknownFormat => texts.import_unknown,
        Failure::Zipped => texts.import_zipped,
        Failure::NoPutty => texts.import_no_putty,
    }
}
