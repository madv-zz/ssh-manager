//! The file window of one session. Everything from the server is shown through
//! `printable`, and nothing is replaced or deleted without a yes.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{
    Align, Color32, Id, Key, Label, Layout, ProgressBar, RichText, ScrollArea, TextEdit, Ui, Window,
};
use tokio::sync::mpsc;
use transfer::{Entry, Error, Existing, Kind, Removal, printable};

use crate::date::date;
use crate::detach::Desk;
use crate::file_picker::{Picked, Picker};
use crate::files::{Command, Job, Link, Opener, Reply, Transfer};
use crate::lang::{Texts, fill};
use crate::window::dialog;

const PRODUCTION: Color32 = Color32::from_rgb(0xb0, 0x20, 0x20);

struct Row {
    entry: Entry,
    label: String,
}

struct Running {
    job: Job,
    what: Transfer,
}

struct Renaming {
    path: Vec<u8>,
    name: String,
    /// The field has been given the keyboard.
    focused: bool,
}

/// Something that waits for a yes.
enum Question {
    Delete(Removal),
    Replace(Transfer),
    /// Files dropped on a production host.
    /// Where to is fixed when the question is asked: a listing may still
    /// arrive before the answer.
    Upload(Vec<PathBuf>, Vec<u8>),
}

pub struct FilesWindow {
    /// The user closed the window.
    pub closed: bool,
    /// Keeps the windows of two tabs apart.
    id: u64,
    commands: mpsc::UnboundedSender<Command>,
    replies: Receiver<Reply>,
    ready: bool,
    /// The session or SFTP ended; nothing more can be asked.
    over: bool,
    /// The directory shown, empty until the first one arrives.
    directory: Vec<u8>,
    /// The directory last asked for.
    asked: Vec<u8>,
    rows: Vec<Row>,
    refused: usize,
    truncated: bool,
    /// The number of the last listing asked for; older answers are ignored.
    wanted: u64,
    loading: bool,
    selected: Option<usize>,
    /// Where downloads go.
    pub folder: String,
    /// A local file to send.
    pub source: String,
    /// The question which file that is.
    picker: Option<Picker>,
    renaming: Option<Renaming>,
    questions: VecDeque<Question>,
    running: Vec<Running>,
    status: String,
    /// What was asked of the server, for the audit log.
    notes: Vec<String>,
}

impl Drop for FilesWindow {
    fn drop(&mut self) {
        for running in &self.running {
            running.job.cancel.cancel();
        }
    }
}

impl FilesWindow {
    pub fn open(opener: &Opener) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let (commands, to_session) = mpsc::unbounded_channel();
        let (from_session, replies) = channel();
        let _ = opener.send(Link {
            commands: to_session,
            replies: from_session,
        });
        let mut window = Self {
            closed: false,
            id: COUNTER.fetch_add(1, Ordering::Relaxed),
            commands,
            replies,
            ready: false,
            over: false,
            directory: Vec::new(),
            asked: Vec::new(),
            rows: Vec::new(),
            refused: 0,
            truncated: false,
            wanted: 0,
            loading: false,
            selected: None,
            folder: String::new(),
            source: String::new(),
            picker: None,
            renaming: None,
            questions: VecDeque::new(),
            running: Vec::new(),
            status: String::new(),
            notes: Vec::new(),
        };
        window.list(Vec::new());
        window
    }

    /// A dialog of this window is open; the keyboard is not the session's.
    pub fn asking(&self) -> bool {
        self.renaming.is_some() || self.picker.is_some() || !self.questions.is_empty()
    }

    fn send(&mut self, command: Command) {
        // A session that ended no longer listens; `receive` notices.
        let _ = self.commands.send(command);
    }

    fn list(&mut self, path: Vec<u8>) {
        self.wanted += 1;
        self.loading = true;
        self.asked.clone_from(&path);
        self.send(Command::List {
            number: self.wanted,
            path,
        });
    }

    /// What was asked of the server since the last call, for the audit log:
    /// names only, never contents.
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// Show another directory of the server.
    pub fn go_to(&mut self, path: Vec<u8>) {
        self.list(path);
    }

    fn start(&mut self, what: Transfer, existing: Existing) {
        let job = Job::new();
        let kind = match &what {
            Transfer::Download { .. } => "download",
            Transfer::Upload { .. } => "upload",
        };
        let again = match existing {
            Existing::Replace => ", replacing",
            Existing::Refuse => "",
        };
        let remote = what.remote().map(|p| text_of(&p)).unwrap_or_default();
        self.notes.push(format!("{kind}{again}: {remote}"));
        self.running.push(Running {
            job: job.clone(),
            what: what.clone(),
        });
        self.status.clear();
        self.send(Command::Transfer {
            job,
            what,
            existing,
        });
    }

    fn upload(&mut self, source: PathBuf, directory: Vec<u8>, texts: &Texts) {
        if !source.is_absolute() {
            texts.files_full_path.clone_into(&mut self.status);
            return;
        }
        self.start(Transfer::Upload { source, directory }, Existing::Refuse);
    }

    fn download(&mut self, index: usize, texts: &Texts) {
        let folder = PathBuf::from(&self.folder);
        if !folder.is_absolute() {
            texts.files_full_path.clone_into(&mut self.status);
            return;
        }
        let Some(row) = self.rows.get(index) else {
            return;
        };
        let what = Transfer::Download {
            remote: row.entry.path_in(&self.directory),
            name: row.entry.name.clone(),
            folder,
        };
        self.start(what, Existing::Refuse);
    }

    /// Handle what the session sent. Also while the window is not shown.
    pub fn receive(&mut self, texts: &Texts) {
        loop {
            match self.replies.try_recv() {
                Ok(reply) => self.apply(reply, texts),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !self.over {
                        self.over = true;
                        self.loading = false;
                        self.running.clear();
                        self.questions.clear();
                        self.renaming = None;
                        if self.status.is_empty() {
                            texts.files_over.clone_into(&mut self.status);
                        }
                    }
                    break;
                }
            }
        }
    }

    fn apply(&mut self, reply: Reply, texts: &Texts) {
        match reply {
            Reply::Ready { folder } => {
                self.ready = true;
                if self.folder.is_empty() {
                    self.folder = folder;
                }
            }
            Reply::Listed { number, result } => {
                if number != self.wanted {
                    return;
                }
                self.loading = false;
                match result {
                    Ok((directory, listing)) => {
                        if self.directory != directory {
                            self.status.clear();
                        }
                        self.directory = directory;
                        self.refused = listing.refused;
                        self.truncated = listing.truncated;
                        self.selected = None;
                        self.rows = listing
                            .entries
                            .into_iter()
                            .map(|entry| Row {
                                label: entry.label(),
                                entry,
                            })
                            .collect();
                    }
                    Err(error) => self.status = describe(&error, texts),
                }
            }
            Reply::Transferred { job, result } => {
                let Some(at) = self.running.iter().position(|r| r.job.id == job) else {
                    return;
                };
                let Running { what, .. } = self.running.remove(at);
                let uploaded = matches!(what, Transfer::Upload { .. });
                match result {
                    Ok(()) => texts.files_done.clone_into(&mut self.status),
                    // Ask, and only then send it again.
                    Err(Error::Exists) => self.questions.push_back(Question::Replace(what)),
                    Err(error) => self.status = describe(&error, texts),
                }
                if uploaded {
                    // Where the user is going, not where they were.
                    self.list(self.asked.clone());
                }
            }
            Reply::Changed(result) => {
                match result {
                    Ok(()) => texts.files_done.clone_into(&mut self.status),
                    Err(error) => self.status = describe(&error, texts),
                }
                self.list(self.asked.clone());
            }
            Reply::Looked(Ok(removal)) => self.questions.push_back(Question::Delete(removal)),
            Reply::Looked(Err(error)) => self.status = describe(&error, texts),
            Reply::Failed(error) => {
                self.over = true;
                self.loading = false;
                self.status = describe(&error, texts);
            }
        }
    }

    /// Draw the window. `host` is the title of the tab.
    /// `front` says that the tab is the one in front: only then files dropped
    /// on the main window are for it.
    pub fn show(&mut self, ui: &Ui, host: &str, production: bool, front: bool, texts: &Texts) {
        self.receive(texts);
        if front && Desk::installed(ui.ctx()) {
            self.dropped(ui, production, texts);
        }
        let title = fill(texts.files_title, &[host]);
        let window = Window::new(title.clone())
            .id(Id::new(("files", self.id)))
            .default_size([560.0, 340.0])
            .default_pos([230.0, 70.0]);
        let key = format!("files {}", self.id);
        // Inside the main window there is no close button: the button that
        // opened it also closes it. A window of its own has the system's.
        let size = [640.0, 480.0];
        self.closed |= crate::detach::show(ui, &key, &title, size, window, None, |ui| {
            if production {
                banner(ui, host, texts);
            }
            self.contents(ui, texts);
            self.dropped(ui, production, texts);
            self.ask(ui, host, production, texts);
        });
    }

    fn contents(&mut self, ui: &mut Ui, texts: &Texts) {
        let live = self.ready && !self.over;
        let shown = !self.directory.is_empty();
        ui.horizontal(|ui| {
            ui.add_enabled_ui(live && shown, |ui| {
                if ui.button(texts.files_up).clicked() {
                    self.list(parent(&self.directory));
                }
                if ui.button(texts.files_home).clicked() {
                    self.list(Vec::new());
                }
                if ui.button(texts.files_refresh).clicked() {
                    self.list(self.directory.clone());
                }
            });
            ui.add(Label::new(RichText::new(text_of(&self.directory)).monospace()).truncate());
        });
        if !self.ready && !self.over {
            ui.label(texts.files_connecting);
        } else if self.loading {
            ui.label(texts.files_loading);
        }
        ui.separator();
        self.entries(ui, texts);
        if self.refused > 0 {
            let count = self.refused.to_string();
            ui.label(fill(texts.files_refused, &[&count]));
        }
        if self.truncated {
            ui.label(texts.files_truncated);
        }
        ui.separator();
        ui.add_enabled_ui(live && shown, |ui| self.actions(ui, texts));
        self.progress(ui, texts);
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
    }

    fn entries(&mut self, ui: &mut Ui, texts: &Texts) {
        let height = ui.spacing().interact_size.y;
        let mut enter = None;
        let count = self.rows.len();
        ScrollArea::vertical()
            .max_height(200.0)
            .min_scrolled_height(200.0)
            .auto_shrink([false, false])
            .show_rows(ui, height, count, |ui, range| {
                for index in range {
                    let row = &self.rows[index];
                    let mark = match row.entry.kind {
                        Kind::Directory => "/",
                        Kind::Link => "@",
                        Kind::File | Kind::Other => "",
                    };
                    let name = format!("{}{mark}", row.label);
                    let bytes = (row.entry.kind == Kind::File)
                        .then_some(row.entry.size)
                        .flatten();
                    let modified = row.entry.modified.map(|at| date(at.into()));
                    let chosen = self.selected == Some(index);
                    let response = entry(ui, chosen, name, bytes, modified);
                    if response.clicked() {
                        self.selected = Some(index);
                    }
                    if response.double_clicked()
                        && matches!(row.entry.kind, Kind::Directory | Kind::Link)
                    {
                        enter = Some(row.entry.path_in(&self.directory));
                    }
                }
                if count == 0 && !self.loading && !self.directory.is_empty() {
                    ui.label(texts.files_empty);
                }
            });
        if let Some(path) = enter {
            self.list(path);
        }
    }

    fn actions(&mut self, ui: &mut Ui, texts: &Texts) {
        let selected = self.selected.and_then(|at| {
            let row = self.rows.get(at)?;
            Some((at, row.entry.kind, row.entry.path_in(&self.directory)))
        });
        ui.horizontal(|ui| {
            let kind = selected.as_ref().map(|(_, kind, _)| *kind);
            let enters = matches!(kind, Some(Kind::Directory | Kind::Link));
            if ui
                .add_enabled(enters, egui::Button::new(texts.files_enter))
                .clicked()
                && let Some((_, _, path)) = &selected
            {
                self.list(path.clone());
            }
            let fetches = matches!(kind, Some(Kind::File | Kind::Link));
            if ui
                .add_enabled(fetches, egui::Button::new(texts.files_download))
                .clicked()
                && let Some((at, ..)) = selected
            {
                self.download(at, texts);
            }
            let any = selected.is_some();
            if ui
                .add_enabled(any, egui::Button::new(texts.files_rename))
                .clicked()
                && let Some((at, _, path)) = &selected
            {
                // A name that is not text starts empty rather than altered.
                let name = String::from_utf8(self.rows[*at].entry.name.clone());
                let name = name.ok().filter(|name| printable(name) == *name);
                self.renaming = Some(Renaming {
                    path: path.clone(),
                    name: name.unwrap_or_default(),
                    focused: false,
                });
            }
            if ui
                .add_enabled(any, egui::Button::new(texts.delete))
                .clicked()
                && let Some((_, _, path)) = &selected
            {
                self.send(Command::Look { path: path.clone() });
            }
        });
        ui.horizontal(|ui| {
            let label = ui.label(texts.files_folder);
            ui.add(TextEdit::singleline(&mut self.folder).desired_width(f32::INFINITY))
                .labelled_by(label.id);
        });
        ui.horizontal(|ui| {
            let label = ui.label(texts.files_source);
            ui.add(TextEdit::singleline(&mut self.source).desired_width(300.0))
                .labelled_by(label.id);
            if ui.button(texts.files_choose).clicked() {
                self.picker = Some(Picker::home());
            }
            if ui.button(texts.files_upload).clicked() && !self.source.is_empty() {
                let source = PathBuf::from(self.source.trim());
                self.upload(source, self.directory.clone(), texts);
            }
        });
        ui.label(texts.files_drop_hint);
        if let Some(picker) = self.picker.take() {
            match picker.show(ui, texts) {
                Picked::Open(picker) => self.picker = Some(picker),
                Picked::Chosen(path) => self.source = path.display().to_string(),
                Picked::Nothing => {}
            }
        }
    }

    fn progress(&mut self, ui: &mut Ui, texts: &Texts) {
        for running in &self.running {
            let name = running.what.local().map(|path| local_text(&path));
            let name = name.unwrap_or_default();
            let progress = running.job.progress.lock().ok().and_then(|p| *p);
            let (done, total) = progress.map_or((0, 0), |p| (p.received, p.total));
            ui.horizontal(|ui| {
                if ui.button(texts.cancel).clicked() {
                    running.job.cancel.cancel();
                }
                // Only for the eye: a float is exact enough for a bar.
                #[expect(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
                let part = if total == 0 {
                    0.0
                } else {
                    (done as f64 / total as f64) as f32
                };
                ui.add(ProgressBar::new(part).desired_width(150.0));
                ui.label(format!("{} / {}", size(done), size(total)));
                ui.add(Label::new(name).truncate());
            });
        }
    }

    /// Files dragged onto the program go into the directory shown.
    fn dropped(&mut self, ui: &Ui, production: bool, texts: &Texts) {
        if !self.ready || self.over || self.directory.is_empty() || self.asking() {
            return;
        }
        let paths: Vec<PathBuf> = ui.input(|i| {
            let files = i.raw.dropped_files.iter();
            files.filter_map(|file| file.path.clone()).collect()
        });
        if production && !paths.is_empty() {
            // A drop is easy to make by accident.
            let directory = self.directory.clone();
            self.questions.push_back(Question::Upload(paths, directory));
            return;
        }
        for path in paths {
            self.upload(path, self.directory.clone(), texts);
        }
    }

    fn ask(&mut self, ui: &Ui, host: &str, production: bool, texts: &Texts) {
        let escape = ui.input(|i| i.key_pressed(Key::Escape));
        if let Some(question) = self.questions.pop_front() {
            let (title, what, path, yes) = match &question {
                Question::Delete(removal) => (
                    texts.files_delete_title,
                    fill(
                        match removal.kind() {
                            Kind::Directory => texts.files_delete_directory,
                            Kind::Link => texts.files_delete_link,
                            Kind::File => texts.files_delete_file,
                            Kind::Other => texts.files_delete_other,
                        },
                        &[host],
                    ),
                    exact(removal.path()),
                    texts.really_delete,
                ),
                Question::Upload(paths, directory) => (
                    texts.files_drop_title,
                    fill(texts.files_drop_production, &[host, &text_of(directory)]),
                    paths.iter().map(|p| local_text(p)).collect(),
                    texts.files_upload,
                ),
                Question::Replace(what) => {
                    let (text, path) = match what {
                        Transfer::Download { .. } => (
                            texts.files_replace_local.to_owned(),
                            what.local().map(|p| vec![local_text(&p)]),
                        ),
                        Transfer::Upload { .. } => (
                            fill(texts.files_replace_remote, &[host]),
                            what.remote().map(|p| exact(&p)),
                        ),
                    };
                    (
                        texts.files_replace_title,
                        text,
                        path.unwrap_or_default(),
                        texts.files_replace,
                    )
                }
            };
            let mut decision = escape.then_some(false);
            dialog(ui, title, |ui| {
                if production {
                    banner(ui, host, texts);
                }
                ui.label(what);
                // However many there are, the buttons stay in the window.
                egui::ScrollArea::vertical()
                    .max_height(160.0)
                    .show(ui, |ui| {
                        for line in &path {
                            ui.monospace(line);
                        }
                    });
                ui.horizontal(|ui| {
                    // Cancel comes first; Enter does not agree.
                    if ui.button(texts.cancel).clicked() {
                        decision = Some(false);
                    }
                    if ui.button(yes).clicked() {
                        decision = Some(true);
                    }
                });
            });
            match (decision, question) {
                (Some(true), Question::Delete(removal)) => {
                    let path = text_of(removal.path());
                    self.notes.push(format!("delete: {path}"));
                    self.send(Command::Remove(removal));
                }
                (Some(true), Question::Upload(paths, directory)) => {
                    for path in paths {
                        self.upload(path, directory.clone(), texts);
                    }
                }
                (Some(true), Question::Replace(what)) => self.start(what, Existing::Replace),
                (Some(false), _) => {}
                (None, question) => self.questions.push_front(question),
            }
        } else if let Some(mut renaming) = self.renaming.take() {
            let mut decision = escape.then_some(false);
            dialog(ui, texts.files_rename, |ui| {
                if production {
                    banner(ui, host, texts);
                }
                for line in exact(&renaming.path) {
                    ui.monospace(line);
                }
                let label = ui.label(texts.files_new_name);
                let field = ui
                    .text_edit_singleline(&mut renaming.name)
                    .labelled_by(label.id);
                if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    decision = Some(true);
                } else if !renaming.focused {
                    // The terminal may still hold the keyboard.
                    renaming.focused = true;
                    field.request_focus();
                }
                ui.horizontal(|ui| {
                    if ui.button(texts.cancel).clicked() {
                        decision = Some(false);
                    }
                    if ui.button(texts.files_rename_now).clicked() {
                        decision = Some(true);
                    }
                });
            });
            match decision {
                Some(true) => {
                    let (from, to) = (text_of(&renaming.path), printable(&renaming.name));
                    self.notes.push(format!("rename: {from} to {to}"));
                    self.send(Command::Rename {
                        path: renaming.path,
                        name: renaming.name.into_bytes(),
                    });
                }
                Some(false) => {}
                None => self.renaming = Some(renaming),
            }
        }
    }
}

fn banner(ui: &mut Ui, host: &str, texts: &Texts) {
    let text = fill(texts.production, &[host]);
    ui.label(
        RichText::new(text)
            .color(Color32::WHITE)
            .background_color(PRODUCTION),
    );
}

/// A path of the server, made safe to show.
fn text_of(path: &[u8]) -> String {
    printable(&String::from_utf8_lossy(path))
}

fn local_text(path: &Path) -> String {
    printable(&path.display().to_string())
}

/// What a confirmation shows. When characters had to be replaced, two names
/// can look the same, so the bytes are written out as well.
fn exact(path: &[u8]) -> Vec<String> {
    let shown = text_of(path);
    if shown.as_bytes() == path {
        vec![shown]
    } else {
        vec![shown, path.escape_ascii().to_string()]
    }
}

/// The directory above; the root is above itself.
fn parent(path: &[u8]) -> Vec<u8> {
    let trimmed = path.strip_suffix(b"/").unwrap_or(path);
    match trimmed.iter().rposition(|&b| b == b'/') {
        Some(0) | None => b"/".to_vec(),
        Some(at) => trimmed[..at].to_vec(),
    }
}

/// One line of a folder, here and in the chooser: the name, and on the right
/// the date and the size.
pub(crate) fn entry(
    ui: &mut Ui,
    chosen: bool,
    name: String,
    bytes: Option<u64>,
    modified: Option<String>,
) -> egui::Response {
    ui.horizontal(|ui| {
        let response = ui
            .with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.set_width(ui.available_width() - 180.0);
                ui.selectable_label(chosen, name)
            })
            .inner;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(modified.unwrap_or_default());
            if let Some(bytes) = bytes {
                ui.label(size(bytes));
            }
        });
        response
    })
    .inner
}

fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let (mut unit, mut scale) = (0, 1024_u64);
    while unit + 1 < UNITS.len() && bytes / scale >= 1024 {
        unit += 1;
        scale *= 1024;
    }
    let tenths = u128::from(bytes) * 10 / u128::from(scale);
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

fn describe(error: &Error, texts: &Texts) -> String {
    let text = match error {
        Error::Open(_) => texts.files_err_open,
        Error::NotFound => texts.files_err_not_found,
        Error::Denied => texts.files_err_denied,
        Error::Server(message) => return fill(texts.files_err_server, &[message]),
        Error::Lost => texts.files_err_lost,
        Error::Timeout => texts.timeout,
        Error::Protocol => texts.files_err_protocol,
        Error::NotAFile => texts.files_err_not_file,
        Error::NoSize => texts.files_err_no_size,
        Error::UnsafeName => texts.files_err_name,
        Error::Exists => texts.files_err_exists,
        Error::Cancelled => texts.files_err_cancelled,
        Error::Incomplete { .. } => texts.files_err_incomplete,
        Error::Changed { .. } => texts.files_err_changed,
        Error::CannotReplace => texts.files_err_cannot_replace,
        Error::NotEmpty => texts.files_err_not_empty,
        Error::Replaced => texts.files_err_replaced,
        Error::Local(error) => return fill(texts.files_err_local, &[&error.to_string()]),
    };
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::{exact, parent, size};

    #[test]
    fn above_and_sizes() {
        for (path, above) in [
            ("/a/b", "/a"),
            ("/a/b/", "/a"),
            ("/a", "/"),
            ("/", "/"),
            ("a", "/"),
        ] {
            assert_eq!(parent(path.as_bytes()), above.as_bytes(), "{path}");
        }
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1536), "1.5 KiB");
        assert_eq!(size(5 << 30), "5.0 GiB");
        assert_eq!(size(u64::MAX), "16777215.9 TiB");
    }

    /// A confirmation never leaves open which name is meant.
    #[test]
    fn a_confirmation_writes_out_what_cannot_be_shown() {
        assert_eq!(exact(b"/d/x"), ["/d/x"]);
        assert_eq!(exact(b"/d/a\x1b"), ["/d/a\u{fffd}", "/d/a\\x1b"]);
        assert_eq!(exact(b"/d/a\xff"), ["/d/a\u{fffd}", "/d/a\\xff"]);
    }
}
