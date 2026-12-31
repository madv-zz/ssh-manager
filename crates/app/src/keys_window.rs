//! The keys kept in the vault: make, import, choose hosts, copy, delete.

use std::path::Path;

use egui::{ComboBox, Grid, TextEdit, Ui, Window};
use ssh::keygen::{self, KeyError, KeyType, StoredForm};
use zeroize::{Zeroize, Zeroizing};

use crate::confirm::Removal;
use crate::date;
use crate::file_picker::{Chooser, Want};
use crate::gate::{describe, secret_field};
use crate::host_keys::{self, Remembered, Stays};
use crate::lang::{Texts, fill};
use crate::resolve::Environment;
use crate::storage::{Data, Exception, Storage, StoredKey, StoredPassword};
use crate::window::named;

/// Larger than any private key file.
const MAX_KEY_FILE: u64 = 64 * 1024;

#[derive(Default)]
pub struct KeysWindow {
    choose_key: Chooser,
    choose_key_file: Chooser,
    choose_backup: Chooser,
    pub open: bool,
    name: String,
    kind: KeyType,
    path: String,
    passphrase: String,
    /// The key that is deleted on a second click.
    removal: Removal<(Kept, usize)>,
    /// The host key that is removed after a yes, and what stays then.
    forgetting: Option<(Remembered, Stays)>,
    new_password: StoredPassword,
    new_exception: Exception,
    new_vnc_exception: Exception,
    #[cfg(feature = "rdp")]
    new_ntlm: Exception,
    /// The password in use now; asked before the two below are acted on.
    current: String,
    master: String,
    master_again: String,
    key_file: String,
    backup: String,
    /// A new recovery code, shown until the window closes.
    code: Option<Zeroizing<String>>,
    /// "Lock now" was clicked.
    pub lock: bool,
    drop_key_file: bool,
    /// What the last action on the vault said.
    said: Option<String>,
    problem: Option<&'static str>,
}

impl KeysWindow {
    /// The name the next key gets.
    pub fn set_name(&mut self, name: &str) {
        name.clone_into(&mut self.name);
    }

    /// Returns true when the keys changed. The `known_hosts` files of
    /// `environment` are read to say what removing a host key leaves.
    pub fn show(
        &mut self,
        ui: &Ui,
        storage: &mut Storage,
        environment: Option<&Environment>,
        texts: &Texts,
    ) -> bool {
        let mut open = self.open;
        let mut changed = false;
        crate::detach::show(
            ui,
            "keys",
            texts.keys,
            [700.0, 640.0],
            Window::new(texts.keys).collapsible(false),
            Some(&mut open),
            |ui| {
                let height = ui.available_height().max(420.0);
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| {
                        let data = &mut storage.data;
                        changed |= self.list(ui, &mut data.keys, texts);
                        changed |= self.add(ui, data, texts);
                        if let Some(problem) = self.problem {
                            ui.colored_label(ui.visuals().error_fg_color, problem);
                        }
                        ui.separator();
                        changed |= self.host_keys(ui, data, environment, texts);
                        ui.separator();
                        changed |= self.passwords(ui, data, texts);
                        ui.separator();
                        changed |= self.exceptions(ui, data, texts, false);
                        if cfg!(feature = "vnc") {
                            changed |= self.exceptions(ui, data, texts, true);
                        }
                        ui.separator();
                        #[cfg(feature = "rdp")]
                        {
                            let new = &mut self.new_ntlm;
                            let mut asked = None;
                            let list = &mut data.ntlm;
                            if let Some(note) =
                                crate::desktop::ntlm_exceptions(ui, list, new, &mut asked, texts)
                            {
                                data.note(note);
                                changed = true;
                            }
                            if let Some((index, name)) = asked {
                                self.removal.ask((Kept::Ntlm, index), name);
                            }
                            let mut asked = None;
                            let list = &data.certificates;
                            crate::desktop::remembered_certificates(ui, list, &mut asked, texts);
                            if let Some((index, name)) = asked {
                                self.removal.ask((Kept::Certificate, index), name);
                            }
                            ui.separator();
                        }
                        changed |= self.vault(ui, storage, texts);
                        if let Some(((which, index), name)) = self.removal.confirm(ui, texts)
                            && let Some(note) = removed(&mut storage.data, which, index, &name)
                        {
                            storage.data.note(note);
                            changed = true;
                        }
                    });
            },
        );
        self.open = open;
        if !open {
            self.passphrase.zeroize();
            self.new_password.password.zeroize();
            self.master.zeroize();
            self.master_again.zeroize();
            self.current.zeroize();
            self.said = None;
            self.code = None;
            self.removal = Removal::default();
            self.forgetting = None;
        }
        changed
    }

    fn list(&mut self, ui: &mut Ui, keys: &mut [StoredKey], texts: &Texts) -> bool {
        let mut changed = false;
        if keys.is_empty() {
            ui.label(texts.no_keys);
        }
        Grid::new("keys").striped(true).show(ui, |ui| {
            for (index, key) in keys.iter_mut().enumerate() {
                ui.label(&key.name).on_hover_text(&key.public);
                let hosts = TextEdit::singleline(&mut key.hosts).desired_width(180.0);
                changed |= named(ui, texts.key_hosts_hint, hosts).changed();
                if ui.button(texts.copy_public).clicked() {
                    ui.ctx().copy_text(key.public.clone());
                }
                if ui.button(texts.delete).clicked() {
                    self.removal.ask((Kept::Key, index), key.name.clone());
                }
                ui.end_row();
            }
        });
        changed
    }

    fn add(&mut self, ui: &mut Ui, data: &mut Data, texts: &Texts) -> bool {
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
        ui.horizontal_wrapped(|ui| {
            self.choose_key
                .field(ui, texts.key_path_hint, &mut self.path, Want::File, texts);
            ui.end_row();
            let passphrase = ui.label(texts.passphrase_hint).id;
            secret_field(ui, TextEdit::singleline(&mut self.passphrase)).labelled_by(passphrase);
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
            Some(Ok(form)) => {
                let kept = self.keep(&mut data.keys, form, texts);
                if kept && let Some(key) = data.keys.last() {
                    data.note(format!("key added: {}", key.name));
                }
                kept
            }
        }
    }

    /// The host keys remembered in the vault; one is removed only after a yes
    /// that names its host.
    fn host_keys(
        &mut self,
        ui: &mut Ui,
        data: &mut Data,
        environment: Option<&Environment>,
        texts: &Texts,
    ) -> bool {
        let mut remove = None;
        ui.collapsing(texts.remembered_keys, |ui| {
            let list = host_keys::remembered(&data.known_hosts);
            if list.is_empty() {
                ui.label(texts.no_remembered_keys);
            }
            for entry in list {
                let asked = self
                    .forgetting
                    .clone()
                    .filter(|(asked, _)| asked.line == entry.line);
                let mut cancel = false;
                ui.horizontal(|ui| {
                    ui.label(format!("{}  {}", entry.listed, entry.algorithm));
                    if entry.fingerprint.is_empty() {
                        ui.label(texts.remembered_unreadable);
                    } else {
                        ui.monospace(&entry.fingerprint);
                    }
                    if ui.small_button(texts.forget_key).clicked() {
                        let stays = host_keys::stays(&data.known_hosts, &entry, environment);
                        self.forgetting = Some((entry.clone(), stays));
                    }
                });
                if let Some((_, stays)) = asked {
                    ui.strong(fill(texts.forget_ask, &[&entry.listed]));
                    let warn = ui.visuals().warn_fg_color;
                    for (files, text) in [
                        (&stays.same, texts.forget_in_file),
                        (&stays.other, texts.forget_other_in_file),
                    ] {
                        for file in files {
                            let file = file.display().to_string();
                            ui.colored_label(warn, fill(text, &[&file]));
                        }
                    }
                    if stays.others {
                        ui.colored_label(warn, texts.forget_others);
                    }
                    if stays == Stays::default() {
                        ui.label(texts.forget_asks_again);
                    }
                    ui.horizontal(|ui| {
                        cancel = ui.button(texts.cancel).clicked();
                        if ui.button(texts.forget_yes).clicked() {
                            remove = Some(entry.clone());
                        }
                    });
                }
                if cancel {
                    self.forgetting = None;
                }
            }
        });
        let Some(entry) = remove else { return false };
        host_keys::forget(&mut data.known_hosts, &entry.line);
        data.note(format!("host key removed: {}", entry.listed));
        self.forgetting = None;
        true
    }

    fn passwords(&mut self, ui: &mut Ui, data: &mut Data, texts: &Texts) -> bool {
        ui.strong(texts.passwords);
        for (index, stored) in data.passwords.iter().enumerate() {
            ui.horizontal(|ui| {
                let port = stored.port.map(|p| format!("  :{p}")).unwrap_or_default();
                ui.label(format!("{}  {}{port}", stored.hosts, stored.user));
                if ui.small_button(texts.delete).clicked() {
                    self.removal
                        .ask((Kept::Password, index), stored.hosts.clone());
                }
            });
        }
        let mut changed = false;
        let new = &mut self.new_password;
        Grid::new("new password").num_columns(2).show(ui, |ui| {
            let field = |text| TextEdit::singleline(text).desired_width(140.0);
            named(ui, texts.password_hosts_hint, field(&mut new.hosts));
            ui.end_row();
            named(ui, texts.password_user_hint, field(&mut new.user));
            ui.end_row();
            let label = ui.label(texts.password_title);
            secret_field(ui, field(&mut *new.password)).labelled_by(label.id);
            ui.end_row();
        });
        ui.horizontal(|ui| {
            let complete = !new.hosts.trim().is_empty() && !new.password.is_empty();
            if ui
                .add_enabled(complete, egui::Button::new(texts.add))
                .clicked()
            {
                let added = std::mem::take(new);
                data.note(format!("password stored for {}", added.hosts));
                data.passwords.push(added);
                changed = true;
            }
        });
        changed
    }

    /// One of the two lists: old SSH algorithms and telnet, or VNC passwords.
    fn exceptions(&mut self, ui: &mut Ui, data: &mut Data, texts: &Texts, vnc: bool) -> bool {
        let (list, new, title, kind) = if vnc {
            let new = &mut self.new_vnc_exception;
            (&mut data.vnc_exceptions, new, texts.vnc_exceptions, "VNC ")
        } else {
            let new = &mut self.new_exception;
            (&mut data.exceptions, new, texts.exceptions, "")
        };
        let mut note = None;
        let today = date::date(date::now());
        let heading = ui.strong(title).id;
        for (index, exception) in list.iter().enumerate() {
            ui.horizontal(|ui| {
                let Exception {
                    hosts,
                    reason,
                    until,
                    algorithms,
                } = exception;
                let only = algorithms.join(", ");
                ui.label(format!("{hosts}  {until}  {reason}  {only}"));
                if *until < today {
                    ui.colored_label(ui.visuals().warn_fg_color, texts.expired);
                }
                if ui.small_button(texts.delete).clicked() {
                    let which = if vnc { Kept::Vnc } else { Kept::Exception };
                    self.removal.ask((which, index), hosts.clone());
                }
            });
        }
        let mut changed = false;
        Grid::new(("new exception", vnc))
            .num_columns(2)
            .show(ui, |ui| {
                let field = |text| TextEdit::singleline(text).desired_width(140.0);
                named(ui, texts.password_hosts_hint, field(&mut new.hosts)).labelled_by(heading);
                ui.end_row();
                named(ui, texts.exception_reason, field(&mut new.reason));
                ui.end_row();
                named(ui, texts.exception_until, field(&mut new.until));
                ui.end_row();
            });
        ui.horizontal(|ui| {
            let complete = !new.hosts.trim().is_empty()
                && !new.reason.trim().is_empty()
                && date::is_date(&new.until)
                && new.until >= today;
            if ui
                .add_enabled(complete, egui::Button::new(texts.add))
                .clicked()
            {
                let added = std::mem::take(new);
                note = Some(format!(
                    "{kind}exception added for {} until {}: {}",
                    added.hosts, added.until, added.reason
                ));
                list.push(added);
                changed = true;
            }
        });
        if let Some(note) = note {
            data.note(note);
        }
        changed
    }

    /// The master password and the audit log.
    fn vault(&mut self, ui: &mut Ui, storage: &mut Storage, texts: &Texts) -> bool {
        let mut changed = false;
        ui.horizontal(|ui| {
            let label = ui.label(texts.current_password);
            let field = TextEdit::singleline(&mut self.current).desired_width(200.0);
            secret_field(ui, field).labelled_by(label.id);
        });
        Grid::new("new master").num_columns(2).show(ui, |ui| {
            let field = |text| TextEdit::singleline(text).desired_width(140.0);
            let label = ui.label(texts.password);
            secret_field(ui, field(&mut self.master)).labelled_by(label.id);
            ui.end_row();
            let label = ui.label(texts.password_again);
            secret_field(ui, field(&mut self.master_again)).labelled_by(label.id);
            ui.end_row();
        });
        ui.horizontal(|ui| {
            if ui.button(texts.change_password).clicked() {
                self.said = Some(if self.master != self.master_again {
                    texts.passwords_differ.to_owned()
                } else {
                    let file = Some(self.key_file.trim()).filter(|p| !p.is_empty());
                    let path = file.map(Path::new);
                    let drop = self.drop_key_file;
                    match storage.change_password(&self.current, &self.master, path, drop) {
                        Ok(code) => {
                            storage.data.note("master password changed");
                            changed = true;
                            self.drop_key_file = false;
                            // The old code no longer opens the vault.
                            if code.is_some() {
                                storage.data.note("recovery code made");
                                self.code = code;
                            }
                            texts.changed.to_owned()
                        }
                        Err(error) => describe(&error, texts),
                    }
                });
                self.current.zeroize();
                self.master.zeroize();
                self.master_again.zeroize();
            }
        });
        if storage.uses_key_file() {
            ui.checkbox(&mut self.drop_key_file, texts.drop_key_file);
        }
        ui.horizontal(|ui| {
            let want = Want::New("ssh-manager.key");
            self.choose_key_file
                .field(ui, texts.key_file_path, &mut self.key_file, want, texts);
            if ui.button(texts.make_key_file).clicked() {
                self.said = Some(
                    match storage.make_key_file(Path::new(self.key_file.trim())) {
                        Ok(()) => {
                            storage.data.note("key file made");
                            changed = true;
                            texts.key_file_made.to_owned()
                        }
                        Err(error) => describe(&error, texts),
                    },
                );
            }
        });
        if ui.button(texts.new_recovery).clicked() {
            match storage.new_recovery_code(&self.current) {
                Ok(code) => {
                    storage.data.note("recovery code made");
                    changed = true;
                    self.code = Some(code);
                }
                Err(error) => self.said = Some(describe(&error, texts)),
            }
            self.current.zeroize();
        }
        if let Some(code) = &self.code {
            ui.monospace(code.as_str());
            ui.label(texts.recovery_shown);
        }
        ui.horizontal(|ui| {
            let want = Want::New("ssh-manager-backup");
            self.choose_backup
                .field(ui, texts.backup_path, &mut self.backup, want, texts);
            if ui.button(texts.backup).clicked() {
                self.said = Some(match storage.backup(Path::new(self.backup.trim())) {
                    Ok(()) => {
                        storage.data.note("backup made");
                        changed = true;
                        texts.backup_made.to_owned()
                    }
                    Err(error) => describe(&error, texts),
                });
            }
        });
        self.lock |= ui.button(texts.lock_now).clicked();
        ui.horizontal(|ui| {
            ui.label(texts.audit_log);
            if ui.button(texts.export).clicked() {
                storage.data.note("audit log exported");
                changed = true;
                self.said = Some(match storage.export_log() {
                    Ok(path) => fill(texts.exported_to, &[&path.display().to_string()]),
                    Err(error) => describe(&error, texts),
                });
            }
        });
        if let Some(said) = &self.said {
            ui.label(said);
        }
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
            private: form.private.to_string().into(),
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

impl Drop for KeysWindow {
    fn drop(&mut self) {
        self.master.zeroize();
        self.master_again.zeroize();
        self.current.zeroize();
        self.passphrase.zeroize();
        self.new_password.password.zeroize();
    }
}

/// The lists of the vault window something can be removed from.
#[derive(Clone, Copy)]
#[cfg_attr(
    not(feature = "rdp"),
    allow(dead_code, reason = "two lists are only shown with Remote Desktop")
)]
enum Kept {
    Key,
    Password,
    Exception,
    Vnc,
    Ntlm,
    Certificate,
}

/// Remove what was agreed to, if it is still there under that name; returns
/// the line for the audit log.
fn removed(data: &mut Data, which: Kept, index: usize, name: &str) -> Option<String> {
    fn take<T>(list: &mut Vec<T>, index: usize, name: &str, of: impl Fn(&T) -> &str) -> bool {
        let same = list.get(index).is_some_and(|item| of(item) == name);
        if same {
            list.remove(index);
        }
        same
    }
    let (gone, what) = match which {
        Kept::Key => (
            take(&mut data.keys, index, name, |k| &k.name),
            "key deleted:",
        ),
        Kept::Password => {
            let gone = take(&mut data.passwords, index, name, |p| &p.hosts);
            (gone, "password removed for")
        }
        Kept::Exception => {
            let gone = take(&mut data.exceptions, index, name, |e| &e.hosts);
            (gone, "exception removed for")
        }
        Kept::Vnc => {
            let gone = take(&mut data.vnc_exceptions, index, name, |e| &e.hosts);
            (gone, "VNC exception removed for")
        }
        Kept::Ntlm => {
            let gone = take(&mut data.ntlm, index, name, |e| &e.hosts);
            (gone, "NTLM exception removed for")
        }
        Kept::Certificate => {
            let gone = take(&mut data.certificates, index, name, |c| &c.host);
            (gone, "certificate removed:")
        }
    };
    gone.then(|| format!("{what} {name}"))
}
