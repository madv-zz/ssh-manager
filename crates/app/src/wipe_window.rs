//! The screen of "Wipe all": what goes, what stays, and the phrase to type.

use std::path::{Path, PathBuf};

use egui::{ScrollArea, TextEdit, Ui, Window};
use zeroize::Zeroize;

use crate::file_picker::{Chooser, Want};
use crate::gate::{describe, secret};
use crate::lang::{Texts, fill};
use crate::storage::{Data, Storage, log_text};
use crate::wipe::{self, KeyUse, Outside, Places, Report, Request};

/// What only the vault can tell.
struct Known {
    keys: Vec<KeyUse>,
    /// Host patterns of the stored passwords.
    passwords: Vec<String>,
    outside: Vec<Outside>,
    /// The audit log, which goes with the vault.
    log: String,
}

impl Known {
    fn of(data: &Data) -> Self {
        Self {
            keys: wipe::key_overview(data),
            passwords: data.passwords.iter().map(|p| p.hosts.clone()).collect(),
            outside: wipe::outside(data),
            log: log_text(data),
        }
    }
}

#[derive(Default)]
pub struct WipeWindow {
    choose_key_file: Chooser,
    choose_log: Chooser,
    pub open: bool,
    /// Where the data is; without it there is nothing to wipe.
    pub directory: Option<PathBuf>,
    /// The program file to remove at the end; tests leave it `None`.
    pub program: Option<PathBuf>,
    /// The phrase as typed so far.
    pub typed: String,
    /// Destroy the backups and key files too.
    pub outside_too: bool,
    /// For the overview.
    pub password: String,
    key_file: String,
    /// What is there now, read when the window opens.
    files: Option<Vec<String>>,
    known: Option<Known>,
    problem: Option<String>,
    /// Where to keep the audit log, and what came of it.
    log_path: String,
    log_said: Option<String>,
    /// Set once it is done; nothing else is shown after that.
    pub report: Option<Report>,
}

impl WipeWindow {
    /// Drop what came out of the vault; called when it locks.
    pub fn forget(&mut self) {
        self.open = false;
        self.known = None;
        self.files = None;
        self.typed.clear();
        self.outside_too = false;
        self.key_file.clear();
        self.password.zeroize();
        self.log_path.clear();
        self.log_said = None;
    }

    /// Something from the vault, or for it, is in memory here.
    pub fn holds_secrets(&self) -> bool {
        self.known.is_some() || !self.password.is_empty()
    }

    /// Returns true when the user typed the phrase and clicked the button.
    pub fn show(&mut self, ui: &Ui, storage: Option<&Storage>, texts: &Texts) -> bool {
        let Some(directory) = self.directory.clone() else {
            return false;
        };
        if let Some(storage) = storage
            && self.known.is_none()
        {
            self.known = Some(Known::of(&storage.data));
        }
        if self.files.is_none() {
            let places = Places {
                data: directory.clone(),
                program: self.program.clone(),
            };
            self.files = Some(wipe::survey(&places, texts));
        }
        let mut open = self.open;
        let mut go = false;
        let mut cancel = false;
        crate::detach::show(
            ui,
            "wipe",
            texts.wipe_all,
            [600.0, 620.0],
            Window::new(texts.wipe_all).collapsible(false),
            Some(&mut open),
            |ui| {
                // Room for the confirmation below.
                let height = (ui.available_height() - 120.0).max(360.0);
                ScrollArea::vertical().max_height(height).show(ui, |ui| {
                    ui.label(texts.wipe_explain);
                    ui.monospace(directory.display().to_string());
                    for line in self.files.iter().flatten() {
                        ui.monospace(line);
                    }
                    ui.separator();
                    self.vault(ui, &directory, texts);
                    ui.separator();
                    ui.label(texts.wipe_limits);
                });
                ui.separator();
                ui.label(fill(texts.wipe_type, &[texts.wipe_phrase]));
                ui.add(TextEdit::singleline(&mut self.typed).id_salt("wipe phrase"));
                let ready = wipe::confirmed(&self.typed, texts);
                ui.horizontal(|ui| {
                    cancel = ui.button(texts.cancel).clicked();
                    go = ui
                        .add_enabled(ready, egui::Button::new(texts.wipe_now))
                        .clicked();
                });
                if let Some(problem) = &self.problem {
                    ui.colored_label(ui.visuals().error_fg_color, problem);
                }
            },
        );
        self.open = open && !cancel;
        if !self.open {
            self.forget();
        }
        go
    }

    /// The overview, which needs the vault to be open.
    fn vault(&mut self, ui: &mut Ui, directory: &Path, texts: &Texts) {
        let Some(known) = &self.known else {
            ui.label(texts.wipe_no_password);
            if !Storage::exists(directory) {
                return;
            }
            ui.label(texts.password);
            secret(ui, &mut self.password);
            if Storage::wants_key_file(directory) {
                ui.horizontal(|ui| {
                    let (chooser, path) = (&mut self.choose_key_file, &mut self.key_file);
                    chooser.field(ui, texts.key_file_path, path, Want::File, texts);
                });
            }
            if ui.button(texts.wipe_overview).clicked() {
                let file = Some(self.key_file.trim()).filter(|p| !p.is_empty());
                // Opened only to read; closed again at once.
                match Storage::open_with(directory, &self.password, file.map(Path::new)) {
                    Ok(storage) => {
                        self.known = Some(Known::of(&storage.data));
                        self.problem = None;
                    }
                    Err(error) => self.problem = Some(describe(&error, texts)),
                }
                self.password.zeroize();
            }
            return;
        };
        ui.strong(texts.wipe_keys);
        if known.keys.is_empty() {
            ui.label(texts.no_keys);
        }
        for key in &known.keys {
            ui.horizontal_wrapped(|ui| {
                ui.label(&key.name).on_hover_text(&key.public);
                if ui.small_button(texts.copy_public).clicked() {
                    ui.ctx().copy_text(key.public.clone());
                }
                if !key.patterns.trim().is_empty() {
                    ui.weak(&key.patterns);
                }
            });
            let hosts = if key.hosts.is_empty() {
                texts.wipe_no_hosts.to_owned()
            } else {
                key.hosts.join(", ")
            };
            ui.label(format!("    {hosts}"));
        }
        if !known.passwords.is_empty() {
            ui.label(fill(texts.wipe_passwords, &[&known.passwords.join("; ")]));
        }
        ui.separator();
        if self.log_path.is_empty() {
            self.log_path = proposed_log_path();
        }
        ui.horizontal(|ui| {
            let want = Want::New("ssh-manager-audit-log.txt");
            self.choose_log
                .field(ui, texts.wipe_log, &mut self.log_path, want, texts);
            if ui.button(texts.wipe_log_keep).clicked() {
                self.log_said = Some(match keep(directory, &self.log_path, &known.log) {
                    Ok(()) => fill(texts.exported_to, &[self.log_path.trim()]),
                    Err(error) => fill(texts.wipe_log_failed, &[&error.to_string()]),
                });
            }
        });
        if let Some(said) = &self.log_said {
            ui.label(said);
        }
        ui.separator();
        ui.strong(texts.wipe_outside);
        ui.label(texts.wipe_list_incomplete);
        if known.outside.is_empty() {
            return;
        }
        for outside in &known.outside {
            let kind = if outside.key_file {
                texts.wipe_key_file
            } else {
                texts.wipe_backup
            };
            let missing = if outside.ours { "" } else { texts.wipe_gone };
            ui.label(format!("{kind}: {} {missing}", outside.path.display()));
        }
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.outside_too, texts.wipe_outside_too);
            if known.outside.iter().any(|o| o.key_file) {
                ui.colored_label(ui.visuals().warn_fg_color, texts.wipe_key_warning);
            }
        });
    }

    /// Destroy. The vault and all sessions of this window must be closed.
    pub fn destroy(&mut self, texts: &Texts) {
        let Some(directory) = self.directory.clone() else {
            return;
        };
        let outside = self
            .known
            .as_ref()
            .map(|known| known.outside.clone())
            .unwrap_or_default();
        let request = Request {
            places: Places {
                data: directory,
                program: self.program.clone(),
            },
            outside,
            outside_too: self.outside_too,
        };
        match wipe::destroy(&request) {
            Ok(report) => {
                self.forget();
                self.report = Some(report);
            }
            Err(wipe::InUse) => self.problem = Some(texts.vault_in_use.to_owned()),
        }
    }

    /// The screen after it: the result, and nothing to go back to.
    pub fn done(&self, ui: &mut Ui, texts: &Texts) {
        let Some(report) = &self.report else { return };
        ScrollArea::vertical().show(ui, |ui| {
            for line in report.lines(texts) {
                ui.label(line);
            }
            ui.separator();
            ui.label(texts.wipe_limits);
            if ui.button(texts.wipe_close).clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }
}

/// In the home folder of the user, outside what is wiped.
fn proposed_log_path() -> String {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let name = "ssh-manager-audit-log.txt";
    home.map_or_else(PathBuf::new, PathBuf::from)
        .join(name)
        .display()
        .to_string()
}

/// Write the log to a new file that only the user can read. Nothing is
/// replaced, and a place that the wipe would take with it is refused.
fn keep(data: &Path, to: &str, log: &str) -> std::io::Result<()> {
    let to = Path::new(to.trim());
    let parent = to.parent().filter(|p| !p.as_os_str().is_empty());
    let folder = parent.unwrap_or(Path::new(".")).canonicalize()?;
    if folder.starts_with(data.canonicalize()?) {
        return Err(std::io::Error::other("inside the data folder"));
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(to)?;
    std::io::Write::write_all(&mut file, log.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::keep;

    #[test]
    fn the_log_is_kept_outside_and_replaces_nothing() {
        let root = std::env::temp_dir().join(format!("wipe-log-{}", std::process::id()));
        let data = root.join("data");
        std::fs::create_dir_all(&data).expect("dirs");
        let to = root.join("log.txt").display().to_string();
        keep(&data, &to, "first").expect("kept");
        assert!(keep(&data, &to, "second").is_err());
        assert_eq!(std::fs::read(&to).expect("read"), b"first");
        assert!(keep(&data, &data.join("x").display().to_string(), "x").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
