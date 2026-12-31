//! Session logs: which hosts, writing while a session runs, and a window to
//! set it up and export. Off unless a host is named.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use egui::{TextEdit, Ui, Window};
use sessionlog::{DEFAULT_DAYS, LogKey, Summary, Writer};
use zeroize::Zeroizing;

use crate::date;
use crate::lang::{Texts, fill};
use crate::resolve::names;
use crate::storage::{Data, Storage};

const FOLDER: &str = "logs";

/// The key in the vault, made on first use.
fn key(data: &mut Data) -> Option<LogKey> {
    if let Some(key) = read_key(data) {
        return Some(key);
    }
    if !data.log_key.is_empty() {
        // Never replace a key that old logs may need.
        return None;
    }
    let key = LogKey::generate().ok()?;
    let hex: String = key.bytes().iter().map(|b| format!("{b:02x}")).collect();
    data.log_key = hex.into();
    Some(key)
}

fn read_key(data: &Data) -> Option<LogKey> {
    let text = &data.log_key;
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect();
    LogKey::from_bytes(&Zeroizing::new(bytes?))
}

/// The log of one tab; finished when it is dropped.
pub struct SessionLog(Option<Writer>);

impl SessionLog {
    /// `None` when this host is not to be logged. An error says that it should
    /// have been and cannot.
    pub fn start(storage: &mut Storage, host: &str, tag: &str) -> Option<Result<Self, String>> {
        if !names(&storage.data.log_hosts, host, tag) {
            return None;
        }
        let directory = storage.directory().join(FOLDER);
        let Some(key) = key(&mut storage.data) else {
            return Some(Err("log key".to_owned()));
        };
        Some(
            Writer::create(&directory, &key, host, date::now())
                .map(|writer| Self(Some(writer)))
                .map_err(|error| error.to_string()),
        )
    }

    pub fn write(&mut self, output: &[u8]) -> Result<(), String> {
        let Some(writer) = &mut self.0 else {
            return Ok(());
        };
        writer
            .write(date::now(), output)
            .map_err(|error| error.to_string())
    }
}

impl Drop for SessionLog {
    fn drop(&mut self) {
        if let Some(writer) = self.0.take() {
            // A log that cannot be finished is shown as unfinished.
            let _ = writer.finish(date::now());
        }
    }
}

fn days(data: &Data) -> NonZeroU32 {
    NonZeroU32::new(data.log_days).unwrap_or(DEFAULT_DAYS)
}

/// Remove logs past their time; called when the vault opens.
pub fn prune(storage: &Storage) {
    if let Some(key) = read_key(&storage.data) {
        let directory = storage.directory().join(FOLDER);
        // What cannot be removed now is tried again next time.
        let _ = sessionlog::prune(&directory, &key, date::now(), days(&storage.data));
    }
}

#[derive(Default)]
pub struct LogsWindow {
    pub open: bool,
    /// Read when the window opens, and on request.
    logs: Option<Vec<Summary>>,
    said: Option<String>,
}

impl LogsWindow {
    /// Returns true when the settings changed and have to be saved.
    pub fn show(&mut self, ui: &Ui, storage: &mut Storage, texts: &Texts) -> bool {
        let mut open = self.open;
        let mut changed = false;
        crate::detach::show(
            ui,
            "logs",
            texts.session_logs,
            [640.0, 480.0],
            Window::new(texts.session_logs).collapsible(false),
            Some(&mut open),
            |ui| {
                changed |= settings(ui, &mut storage.data, texts);
                ui.separator();
                self.list(ui, storage, texts);
            },
        );
        self.open = open;
        if !open {
            self.logs = None;
            self.said = None;
        }
        changed
    }

    fn list(&mut self, ui: &mut Ui, storage: &mut Storage, texts: &Texts) {
        let directory = storage.directory().join(FOLDER);
        if ui.button(texts.refresh).clicked() {
            self.logs = None;
        }
        let logs = self.logs.get_or_insert_with(|| {
            read_key(&storage.data)
                .and_then(|key| sessionlog::list(&directory, &key).ok())
                .map(|listing| listing.logs)
                .unwrap_or_default()
        });
        let mut wanted: Option<PathBuf> = None;
        egui::ScrollArea::vertical()
            .max_height(300.0)
            .show(ui, |ui| {
                for log in logs.iter().rev() {
                    ui.horizontal(|ui| {
                        ui.label(format!("{}  {}", date::time(log.started), log.host));
                        if ui.small_button(texts.export).clicked() {
                            wanted = Some(log.path.clone());
                        }
                    });
                }
            });
        if let Some(log) = wanted {
            self.said = Some(export(storage, &log, texts));
        }
        if let Some(said) = &self.said {
            ui.label(said);
        }
    }
}

/// Write one log as readable text beside the program.
fn export(storage: &mut Storage, log: &Path, texts: &Texts) -> String {
    let Some(key) = read_key(&storage.data) else {
        return texts.log_failed.to_owned();
    };
    let name = log.file_stem().and_then(|n| n.to_str()).unwrap_or("log");
    let to = storage.directory().join(format!("{name}.txt"));
    match sessionlog::export(log, &key, &to) {
        Ok(_) => {
            storage.data.note("session log exported");
            fill(texts.exported_to, &[&to.display().to_string()])
        }
        Err(error) => error.to_string(),
    }
}

fn settings(ui: &mut Ui, data: &mut Data, texts: &Texts) -> bool {
    let mut changed = false;
    let label = ui.label(texts.log_hosts);
    changed |= ui
        .add(TextEdit::singleline(&mut data.log_hosts).hint_text(texts.password_hosts_hint))
        .labelled_by(label.id)
        .changed();
    let mut kept = days(data).get();
    ui.horizontal(|ui| {
        ui.label(texts.log_days);
        if ui
            .add(egui::DragValue::new(&mut kept).range(1..=3650))
            .changed()
        {
            data.log_days = kept;
            changed = true;
        }
    });
    changed
}
