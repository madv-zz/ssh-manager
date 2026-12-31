//! Choosing a file of another program, looking at what would be taken over,
//! and only then storing it in the vault. Files are read on a thread of their
//! own, so that the window keeps responding.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{Label, RichText, ScrollArea, Ui, Window};
use import::Dropped;

use crate::file_picker::{Chooser, Want};
use crate::host_keys::{self, Offered, Standing};
use crate::imported::{self, Failure, Preview, SavedHost, Why};
use crate::lang::{Texts, fill};
use crate::putty_local;
use crate::resolve::Environment;
use crate::sidebar::HostEntry;
use crate::storage::Data;

#[derive(Default)]
enum State {
    #[default]
    Choosing,
    Reading(Receiver<Result<Read, Failure>>),
    Looking(Box<Looking>),
    Failed(Failure),
    /// What was done, when nothing is left to decide.
    Stored(Vec<String>),
}

/// What the reading thread brings back.
struct Read {
    found: imported::Found,
    keys: Vec<Offered>,
    /// Whether the SSH configuration told which `known_hosts` files there are.
    config_compared: bool,
}

#[derive(Default)]
struct Looking {
    preview: Preview,
    rows: Vec<Row>,
    keys: Vec<Offered>,
    config_compared: bool,
    /// What was stored so far; hosts and host keys are decided apart.
    done: Vec<String>,
}

impl Looking {
    fn new_keys(&self) -> usize {
        self.keys
            .iter()
            .filter(|k| k.standing == Standing::New)
            .count()
    }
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
    choose: Chooser,
    pub open: bool,
    path: String,
    state: State,
    /// Where the user's own files are; `None` for this user.
    environment: Option<Environment>,
    /// The user's surroundings and choice about the SSH configuration.
    pub surroundings: Option<Environment>,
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
    /// hosts or host keys were added.
    pub fn show(&mut self, ui: &Ui, data: &mut Data, known: &[HostEntry], texts: &Texts) -> bool {
        self.receive(data, known);
        let mut open = self.open;
        let mut added = false;
        crate::detach::show(
            ui,
            "import",
            texts.import_title,
            [600.0, 480.0],
            Window::new(texts.import_title)
                .collapsible(false)
                .default_width(560.0),
            Some(&mut open),
            |ui| added = self.contents(ui, data, texts),
        );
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
            Ok(Ok(Read {
                found,
                keys,
                config_compared,
            })) => {
                let names = known.iter().map(|h| h.name.as_str());
                let preview = imported::preview(found, names, &data.imported);
                let rows = rows(&preview);
                State::Looking(Box::new(Looking {
                    preview,
                    rows,
                    keys,
                    config_compared,
                    done: Vec::new(),
                }))
            }
        };
    }

    /// Read `path`, or what `PuTTY` has on this computer when there is none.
    fn read(&mut self, ui: &Ui, data: &Data, path: Option<PathBuf>) {
        let surroundings = self
            .surroundings
            .clone()
            .unwrap_or_else(Environment::of_this_user);
        let mut environment = self
            .environment
            .clone()
            .unwrap_or_else(|| surroundings.clone());
        // Only the user says whether the SSH configuration is read.
        environment.read_ssh_config = surroundings.read_ssh_config;
        environment.known_hosts.clone_from(&data.known_hosts);
        let (answer, result) = channel();
        let context = ui.ctx().clone();
        let started = std::thread::Builder::new()
            .name("import".to_owned())
            .spawn(move || {
                let read = match path {
                    Some(path) => imported::read(&path),
                    None => putty_local::read(&environment),
                };
                let read = read.map(|mut found| {
                    let keys = std::mem::take(&mut found.host_keys);
                    let keys = match host_keys::judge(&keys, &environment) {
                        Ok((keys, unreadable)) => {
                            let unreadable = unreadable.into_iter();
                            let unreadable = unreadable.map(|name| (name, Why::Invalid));
                            found.skipped.extend(unreadable);
                            keys
                        }
                        // No key is taken over; the file is named.
                        Err(file) => {
                            let name = file.display().to_string();
                            found.skipped.push((name, Why::Unreadable));
                            Vec::new()
                        }
                    };
                    Read {
                        found,
                        keys,
                        config_compared: environment.read_ssh_config,
                    }
                });
                // Nobody listens any more when the window was closed.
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
            self.choose
                .field(ui, texts.import_path, &mut self.path, Want::Either, texts);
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
            self.read(ui, data, path);
        }
        let (mut store, mut trust, mut cancel) = (false, false, false);
        match &self.state {
            State::Choosing => {}
            State::Reading(_) => {
                ui.label(texts.import_reading);
            }
            State::Failed(failure) => {
                ui.colored_label(ui.visuals().error_fg_color, failed(*failure, texts));
            }
            State::Stored(done) => {
                for line in done {
                    ui.label(line);
                }
            }
            State::Looking(looking) => {
                for line in &looking.done {
                    ui.label(line);
                }
                show_preview(ui, &looking.preview, &looking.rows, texts);
                if !looking.keys.is_empty() {
                    show_keys(ui, looking, texts);
                }
                ui.horizontal(|ui| {
                    cancel = ui.button(texts.cancel).clicked();
                    let count = looking.preview.hosts.len();
                    let label = fill(texts.import_store, &[&count.to_string()]);
                    store = ui
                        .add_enabled(count > 0, egui::Button::new(label))
                        .clicked();
                    if !looking.keys.is_empty() {
                        let count = looking.new_keys();
                        let label = fill(texts.import_trust, &[&count.to_string()]);
                        trust = ui
                            .add_enabled(count > 0, egui::Button::new(label))
                            .clicked();
                    }
                });
            }
        }
        if cancel {
            self.state = State::Choosing;
        }
        if !(store || trust) {
            return false;
        }
        let State::Looking(mut looking) = std::mem::take(&mut self.state) else {
            return false;
        };
        if store {
            let hosts = std::mem::take(&mut looking.preview.hosts);
            let count = hosts.len();
            let hosts = hosts.into_iter().map(|p| p.host);
            data.imported.extend(hosts.collect::<Vec<SavedHost>>());
            data.note(format!("hosts imported: {count}"));
            looking.rows = rows(&looking.preview);
            let done = fill(texts.import_stored, &[&count.to_string()]);
            looking.done.push(done);
        } else {
            let count = trust_keys(data, &looking.keys);
            looking.keys.clear();
            let done = fill(texts.import_trusted, &[&count.to_string()]);
            looking.done.push(done);
        }
        self.state = if looking.preview.hosts.is_empty() && looking.new_keys() == 0 {
            State::Stored(looking.done)
        } else {
            State::Looking(looking)
        };
        true
    }
}

/// Remember the new keys, and only those.
fn trust_keys(data: &mut Data, keys: &[Offered]) -> usize {
    // Against what was there before: two kinds of key of one host both count.
    let before = data.known_hosts.clone();
    let mut count = 0;
    for key in keys.iter().filter(|k| k.still_new(&before)) {
        if !data.known_hosts.is_empty() && !data.known_hosts.ends_with('\n') {
            data.known_hosts.push('\n');
        }
        data.known_hosts.push_str(&key.line);
        data.note(format!(
            "host key imported: {} {}",
            key.listed, key.fingerprint
        ));
        count += 1;
    }
    count
}

fn show_keys(ui: &mut Ui, looking: &Looking, texts: &Texts) {
    ui.separator();
    ui.strong(fill(
        texts.import_keys,
        &[
            &looking.keys.len().to_string(),
            &looking.new_keys().to_string(),
        ],
    ));
    ui.colored_label(ui.visuals().warn_fg_color, texts.import_keys_warning);
    if !looking.config_compared {
        ui.colored_label(ui.visuals().warn_fg_color, texts.import_keys_no_config);
    }
    // What differs from a record is seen first.
    let mut order: Vec<&Offered> = looking.keys.iter().collect();
    order.sort_by_key(|key| match key.standing {
        Standing::Conflict | Standing::Revoked => 0,
        Standing::New => 1,
        Standing::Known => 2,
    });
    let height = ui.text_style_height(&egui::TextStyle::Body);
    ScrollArea::vertical()
        .id_salt("host keys")
        .max_height(160.0)
        .auto_shrink([false, true])
        .show_rows(ui, height, order.len() * 2, |ui, visible| {
            for row in visible {
                let key = order[row / 2];
                let text = if row % 2 == 0 {
                    let standing = match key.standing {
                        Standing::New => texts.import_key_new,
                        Standing::Known => texts.import_key_known,
                        Standing::Conflict => texts.import_key_conflict,
                        Standing::Revoked => texts.import_key_revoked,
                    };
                    let text =
                        RichText::new(format!("{}  {}  —  {standing}", key.listed, key.algorithm));
                    match key.standing {
                        Standing::Conflict | Standing::Revoked => {
                            text.color(ui.visuals().error_fg_color)
                        }
                        Standing::New | Standing::Known => text,
                    }
                } else {
                    RichText::new(format!("    {}", key.fingerprint)).monospace()
                };
                let full = text.text().to_owned();
                ui.add(Label::new(text).truncate()).on_hover_text(full);
            }
        });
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
        .max_height(200.0)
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
