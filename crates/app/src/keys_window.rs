//! The keys kept in the vault: make, import, choose hosts, copy, delete.

use std::path::Path;

use egui::{ComboBox, Grid, TextEdit, Ui, Window};
use ssh::keygen::{self, KeyError, KeyType, StoredForm};
use zeroize::{Zeroize, Zeroizing};

use crate::lang::Texts;
use crate::storage::{Data, StoredKey, StoredPassword};

/// Larger than any private key file.
const MAX_KEY_FILE: u64 = 64 * 1024;

#[derive(Default)]
pub struct KeysWindow {
    pub open: bool,
    name: String,
    kind: KeyType,
    path: String,
    passphrase: String,
    /// The key that is deleted on a second click.
    deleting: Option<usize>,
    new_password: StoredPassword,
    problem: Option<&'static str>,
}

impl KeysWindow {
    /// The name the next key gets.
    pub fn set_name(&mut self, name: &str) {
        name.clone_into(&mut self.name);
    }

    /// Returns true when the keys changed.
    pub fn show(&mut self, ui: &Ui, data: &mut Data, texts: &Texts) -> bool {
        let mut open = self.open;
        let mut changed = false;
        Window::new(texts.keys)
            .open(&mut open)
            .collapsible(false)
            .show(ui.ctx(), |ui| {
                changed |= self.list(ui, &mut data.keys, texts);
                changed |= self.add(ui, &mut data.keys, texts);
                ui.separator();
                changed |= self.passwords(ui, &mut data.passwords, texts);
                ui.separator();
                if let Some(problem) = self.problem {
                    ui.colored_label(ui.visuals().error_fg_color, problem);
                }
            });
        self.open = open;
        if !open {
            self.passphrase.zeroize();
            self.new_password.password.zeroize();
            self.deleting = None;
        }
        changed
    }

    fn list(&mut self, ui: &mut Ui, keys: &mut Vec<StoredKey>, texts: &Texts) -> bool {
        let mut changed = false;
        let mut delete = None;
        if keys.is_empty() {
            ui.label(texts.no_keys);
        }
        Grid::new("keys").striped(true).show(ui, |ui| {
            for (index, key) in keys.iter_mut().enumerate() {
                ui.label(&key.name).on_hover_text(&key.public);
                let hosts = TextEdit::singleline(&mut key.hosts)
                    .hint_text(texts.key_hosts_hint)
                    .desired_width(180.0);
                changed |= ui.add(hosts).changed();
                if ui.button(texts.copy_public).clicked() {
                    ui.ctx().copy_text(key.public.clone());
                }
                let asked = self.deleting == Some(index);
                let label = if asked {
                    texts.really_delete
                } else {
                    texts.delete
                };
                if ui.button(label).clicked() {
                    if asked {
                        delete = Some(index);
                    } else {
                        self.deleting = Some(index);
                    }
                }
                ui.end_row();
            }
        });
        if let Some(index) = delete {
            keys.remove(index);
            self.deleting = None;
            changed = true;
        }
        changed
    }

    fn add(&mut self, ui: &mut Ui, keys: &mut Vec<StoredKey>, texts: &Texts) -> bool {
        let mut made = None;
        ui.horizontal(|ui| {
            ui.label(texts.key_name);
            ui.text_edit_singleline(&mut self.name);
        });
        ui.horizontal(|ui| {
            ComboBox::from_id_salt("key type")
                .selected_text(self.kind.name())
                .show_ui(ui, |ui| {
                    for kind in KeyType::ALL {
                        ui.selectable_value(&mut self.kind, kind, kind.name());
                    }
                });
            if ui.button(texts.generate).clicked() {
                made = Some(
                    keygen::generate(self.kind, self.name.trim()).map_err(|_| texts.key_failed),
                );
            }
        });
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut self.path).hint_text(texts.key_path_hint));
            ui.add(
                TextEdit::singleline(&mut self.passphrase)
                    .password(true)
                    .hint_text(texts.passphrase_hint),
            );
            if ui.button(texts.import).clicked() {
                made = Some(self.import(texts));
            }
        });
        match made {
            None => false,
            Some(Err(problem)) => {
                self.problem = Some(problem);
                false
            }
            Some(Ok(form)) => self.keep(keys, form, texts),
        }
    }

    fn passwords(
        &mut self,
        ui: &mut Ui,
        passwords: &mut Vec<StoredPassword>,
        texts: &Texts,
    ) -> bool {
        let mut delete = None;
        ui.strong(texts.passwords);
        for (index, stored) in passwords.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("{}  {}", stored.hosts, stored.user));
                if ui.small_button(texts.delete).clicked() {
                    delete = Some(index);
                }
            });
        }
        let mut changed = false;
        if let Some(index) = delete {
            passwords.remove(index);
            changed = true;
        }
        let new = &mut self.new_password;
        ui.horizontal(|ui| {
            let field = |text| TextEdit::singleline(text).desired_width(140.0);
            ui.add(field(&mut new.hosts).hint_text(texts.password_hosts_hint));
            ui.add(field(&mut new.user).hint_text(texts.password_user_hint));
            ui.add(
                field(&mut new.password)
                    .password(true)
                    .hint_text(texts.password_title),
            );
            let complete = !new.hosts.trim().is_empty() && !new.password.is_empty();
            if ui
                .add_enabled(complete, egui::Button::new(texts.add))
                .clicked()
            {
                passwords.push(std::mem::take(new));
                changed = true;
            }
        });
        changed
    }

    fn import(&mut self, texts: &Texts) -> Result<StoredForm, &'static str> {
        let text = read_key_file(Path::new(self.path.trim())).ok_or(texts.key_file_unreadable)?;
        let passphrase = Some(self.passphrase.as_str()).filter(|p| !p.is_empty());
        keygen::import(&text, passphrase, self.name.trim()).map_err(|error| match error {
            KeyError::NeedsPassphrase => texts.key_needs_passphrase,
            KeyError::Failed | KeyError::Unreadable => texts.wrong_passphrase,
        })
    }

    fn keep(&mut self, keys: &mut Vec<StoredKey>, form: StoredForm, texts: &Texts) -> bool {
        let name = self.name.trim().to_owned();
        if name.is_empty() || keys.iter().any(|k| k.name == name) {
            self.problem = Some(texts.key_name_needed);
            return false;
        }
        keys.push(StoredKey {
            name,
            private: form.private.to_string(),
            public: form.public,
            hosts: String::new(),
        });
        self.problem = None;
        self.name.clear();
        self.path.clear();
        self.passphrase.zeroize();
        true
    }
}

fn read_key_file(path: &Path) -> Option<Zeroizing<String>> {
    let size = std::fs::metadata(path).ok()?;
    if !size.is_file() || size.len() > MAX_KEY_FILE {
        return None;
    }
    std::fs::read_to_string(path).ok().map(Zeroizing::new)
}
