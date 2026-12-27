//! The first screen: open the vault, make one, or go on without.

use std::path::{Path, PathBuf};

use egui::{Key, Modifiers, TextEdit, Ui};
use zeroize::Zeroize;

use crate::lang::{Texts, fill};
use crate::storage::{Error, Storage};

pub struct Gate {
    directory: PathBuf,
    exists: bool,
    password: String,
    again: String,
    key_file: String,
    wants_key_file: bool,
    backup: String,
    problem: Option<String>,
    said: Option<String>,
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
            wants_key_file,
            key_file: String::new(),
            backup: String::new(),
            said: None,
            directory,
            exists,
            password: String::new(),
            again: String::new(),
            problem: None,
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, texts: &Texts) -> Option<Choice> {
        let mut submit = false;
        let mut skip = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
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
        let first = ui.add(TextEdit::singleline(&mut self.password).password(true));
        submit |= first.lost_focus() && entered(ui);
        if !self.exists {
            ui.label(texts.password_again);
            let second = ui.add(TextEdit::singleline(&mut self.again).password(true));
            submit |= second.lost_focus() && entered(ui);
        }
        if ui.memory(|m| m.focused().is_none()) {
            first.request_focus();
        }
        if self.wants_key_file {
            ui.label(texts.key_file_path);
            let field = ui.text_edit_singleline(&mut self.key_file);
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
            skip |= ui.button(texts.without_storage).clicked();
        });
        if let Some(problem) = &self.problem {
            ui.colored_label(ui.visuals().error_fg_color, problem);
        }
        if let Some(said) = &self.said {
            ui.label(said);
        }
        ui.collapsing(texts.restore, |ui| {
            ui.add(TextEdit::singleline(&mut self.backup).hint_text(texts.backup_path));
            if ui.button(texts.restore_now).clicked() {
                self.restore(texts);
            }
        });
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
        let result = if self.exists {
            Storage::open_with(&self.directory, &self.password, self.key_file())
        } else {
            Storage::create(&self.directory, &self.password)
        };
        match result {
            Ok(storage) => {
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
