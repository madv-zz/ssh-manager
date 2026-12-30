//! The first screen: open the vault, make one, or go on without.

use std::path::{Path, PathBuf};

use egui::{Key, Modifiers, Response, TextEdit, Ui};
use zeroize::Zeroize;

use crate::file_picker::{Chooser, Want};
use crate::lang::{Texts, fill};
use crate::storage::{Error, Storage};

pub struct Gate {
    choose_key_file: Chooser,
    choose_backup: Chooser,
    directory: PathBuf,
    exists: bool,
    password: String,
    again: String,
    key_file: String,
    wants_key_file: bool,
    backup: String,
    problem: Option<String>,
    said: Option<String>,
    /// Locked while in use: only the vault itself opens this screen.
    locked: bool,
    restored: bool,
    /// Changes made before locking that still have to be saved.
    pub(crate) unsaved: Option<vault::Unsaved>,
}

pub enum Choice {
    Opened(Box<Storage>),
    WithoutStorage,
}

impl Gate {
    pub fn new(directory: PathBuf) -> Self {
        let exists = Storage::exists(&directory);
        let wants_key_file = Storage::wants_key_file(&directory);
        Self {
            unsaved: None,
            wants_key_file,
            choose_key_file: Chooser::default(),
            choose_backup: Chooser::default(),
            key_file: String::new(),
            backup: String::new(),
            said: None,
            locked: false,
            restored: false,
            directory,
            exists,
            password: String::new(),
            again: String::new(),
            problem: None,
        }
    }

    /// The screen of a vault that was locked. There is no way around it, and
    /// no other vault can be put in its place.
    pub fn locked(directory: PathBuf) -> Self {
        Self {
            exists: true,
            locked: true,
            ..Self::new(directory)
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, texts: &Texts) -> Option<Choice> {
        let mut submit = false;
        let mut skip =
            !self.locked && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        ui.heading(if self.exists {
            texts.vault_open_title
        } else {
            texts.vault_new_title
        });
        if !self.exists {
            ui.label(fill(
                texts.vault_new_explain,
                &[&vault::MIN_PASSWORD.to_string()],
            ));
        }
        let entered = |ui: &Ui| ui.input(|i| i.key_pressed(Key::Enter));
        ui.label(texts.password);
        let first = secret(ui, &mut self.password);
        submit |= first.lost_focus() && entered(ui);
        if !self.exists {
            ui.label(texts.password_again);
            let second = secret(ui, &mut self.again);
            submit |= second.lost_focus() && entered(ui);
        }
        if ui.memory(|m| m.focused().is_none()) {
            first.request_focus();
        }
        if self.wants_key_file {
            let field = ui
                .horizontal(|ui| {
                    let (chooser, path) = (&mut self.choose_key_file, &mut self.key_file);
                    chooser.field(ui, texts.key_file_path, path, Want::File, texts)
                })
                .inner;
            submit |= field.lost_focus() && entered(ui);
        }
        if self.exists {
            ui.weak(texts.or_recovery);
        }
        ui.horizontal(|ui| {
            let action = if self.exists {
                texts.open
            } else {
                texts.create
            };
            submit |= ui.button(action).clicked();
            skip |= !self.locked && ui.button(texts.without_storage).clicked();
        });
        if let Some(problem) = &self.problem {
            ui.colored_label(ui.visuals().error_fg_color, problem);
        }
        if let Some(said) = &self.said {
            ui.label(said);
        }
        if !self.locked {
            ui.collapsing(texts.restore, |ui| {
                ui.horizontal(|ui| {
                    let (chooser, path) = (&mut self.choose_backup, &mut self.backup);
                    chooser.field(ui, texts.backup_path, path, Want::File, texts);
                });
                // The backup may want a key file when this vault does not.
                if !self.wants_key_file {
                    ui.horizontal(|ui| {
                        let (chooser, path) = (&mut self.choose_key_file, &mut self.key_file);
                        chooser.field(ui, texts.key_file_path, path, Want::File, texts);
                    });
                }
                if ui.button(texts.restore_now).clicked() {
                    self.restore(texts);
                }
            });
        }
        if skip {
            self.forget();
            return Some(Choice::WithoutStorage);
        }
        if submit { self.submit(texts) } else { None }
    }

    fn submit(&mut self, texts: &Texts) -> Option<Choice> {
        if !self.exists && self.password != self.again {
            self.problem = Some(texts.passwords_differ.to_owned());
            return None;
        }
        // Opening reads the file, which does not have these yet.
        if let Some(unsaved) = &self.unsaved {
            if let Err(error) = unsaved.write() {
                let why = describe(&error.into(), texts);
                self.problem = Some(fill(texts.not_saved_yet, &[&why]));
                return None;
            }
            self.unsaved = None;
        }
        let result = if self.exists {
            Storage::open_with(&self.directory, &self.password, self.key_file())
        } else {
            Storage::create(&self.directory, &self.password)
        };
        match result {
            Ok(mut storage) => {
                if self.restored {
                    storage.data.note("backup restored");
                }
                self.forget();
                Some(Choice::Opened(Box::new(storage)))
            }
            Err(error) => {
                self.problem = Some(describe(&error, texts));
                None
            }
        }
    }

    fn key_file(&self) -> Option<&Path> {
        Some(self.key_file.trim())
            .filter(|path| !path.is_empty())
            .map(Path::new)
    }

    fn restore(&mut self, texts: &Texts) {
        let from = Path::new(self.backup.trim());
        let restored = Storage::restore(&self.directory, from, &self.password, self.key_file());
        match restored {
            Ok(()) => {
                self.exists = true;
                self.restored = true;
                self.problem = None;
                self.said = Some(texts.restored.to_owned());
                self.wants_key_file = Storage::wants_key_file(&self.directory);
            }
            Err(error) => self.problem = Some(describe(&error, texts)),
        }
    }

    fn forget(&mut self) {
        self.password.zeroize();
        self.again.zeroize();
    }
}

/// A password field without undo, which would bring a cleared password back.
pub fn secret(ui: &mut Ui, text: &mut String) -> Response {
    secret_field(ui, TextEdit::singleline(text))
}

pub fn secret_field(ui: &mut Ui, field: TextEdit<'_>) -> Response {
    let response = ui.add(field.password(true));
    if let Some(mut state) = TextEdit::load_state(ui.ctx(), response.id) {
        state.clear_undoer();
        state.store(ui.ctx(), response.id);
    }
    response
}

pub fn describe(error: &Error, texts: &Texts) -> String {
    use vault::Error as Vault;
    use vault::format::Problem;
    match error {
        Error::Vault(Vault::WrongPassword) => texts.wrong_password.to_owned(),
        Error::Vault(Vault::PasswordTooShort) => {
            fill(texts.password_short, &[&vault::MIN_PASSWORD.to_string()])
        }
        Error::Vault(Vault::KeyFileNeeded) => texts.key_file_needed.to_owned(),
        Error::KeyFile => texts.key_file_bad.to_owned(),
        Error::SameDrive => texts.same_drive.to_owned(),
        Error::Vault(Vault::InUse) => texts.vault_in_use.to_owned(),
        Error::Vault(Vault::Format(Problem::Newer)) | Error::Content => {
            texts.vault_newer.to_owned()
        }
        Error::Vault(Vault::Damaged | Vault::Format(_)) => texts.vault_damaged.to_owned(),
        Error::Vault(other) => fill(texts.storage_failed, &[&other.to_string()]),
        Error::Io(other) => fill(texts.storage_failed, &[&other.to_string()]),
    }
}
