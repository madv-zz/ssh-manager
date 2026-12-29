//! Changing or removing a host that was imported; the vault keeps them.

use egui::{Key, TextEdit, Ui};

use crate::console_session;
use crate::imported::SavedHost;
use crate::lang::{Texts, fill};
use crate::storage::Data;
use crate::window::dialog;

struct Form {
    /// The name it has now.
    original: String,
    name: String,
    address: String,
    user: String,
    port: String,
    remove: bool,
    invalid: bool,
}

/// The dialog for one imported host.
#[derive(Default)]
pub struct HostEdit {
    form: Option<Form>,
}

impl HostEdit {
    pub fn is_open(&self) -> bool {
        self.form.is_some()
    }

    /// Ask to change `host`, or with `remove` to take it off the list.
    pub fn open(&mut self, host: &SavedHost, remove: bool) {
        self.form = Some(Form {
            original: host.name.clone(),
            name: host.name.clone(),
            address: host.address.clone(),
            user: host.user.clone().unwrap_or_default(),
            port: host.port.map(|p| p.to_string()).unwrap_or_default(),
            remove,
            invalid: false,
        });
    }

    /// True when the vault changed. `taken` are the names of other hosts.
    pub fn show(&mut self, ui: &Ui, data: &mut Data, taken: &[&str], texts: &Texts) -> bool {
        let Some(mut form) = self.form.take() else {
            return false;
        };
        let mut decision = ui.input(|i| i.key_pressed(Key::Escape)).then_some(false);
        dialog(ui, texts.host_edit_title, |ui| {
            if form.remove {
                ui.label(fill(texts.host_remove_explain, &[&form.original]));
            } else {
                for (label, value) in [
                    (texts.host_name, &mut form.name),
                    (texts.host_address, &mut form.address),
                    (texts.host_user, &mut form.user),
                    (texts.host_port, &mut form.port),
                ] {
                    let label = ui.label(label);
                    ui.add(TextEdit::singleline(value)).labelled_by(label.id);
                }
                if form.invalid {
                    ui.colored_label(ui.visuals().error_fg_color, texts.host_invalid);
                }
            }
            ui.horizontal(|ui| {
                // Cancel comes first; Enter does not agree.
                if ui.button(texts.cancel).clicked() {
                    decision = Some(false);
                }
                let yes = if form.remove {
                    texts.host_remove
                } else {
                    texts.host_save
                };
                if ui.button(yes).clicked() {
                    decision = Some(true);
                }
            });
        });
        match decision {
            Some(false) => false,
            None => {
                self.form = Some(form);
                false
            }
            Some(true) => {
                let done = apply(data, &form, taken);
                if !done {
                    form.invalid = true;
                    self.form = Some(form);
                }
                done
            }
        }
    }
}

/// False when the fields cannot be taken, or the host is gone.
fn apply(data: &mut Data, form: &Form, taken: &[&str]) -> bool {
    let Some(at) = data.imported.iter().position(|h| h.name == form.original) else {
        return false;
    };
    if form.remove {
        data.imported.remove(at);
        data.favourites.retain(|n| *n != form.original);
        data.recent.retain(|n| *n != form.original);
        data.note(format!("imported host removed: {}", form.original));
        return true;
    }
    let (name, address, user) = (form.name.trim(), form.address.trim(), form.user.trim());
    let port = match form.port.trim() {
        "" => None,
        text => match text.parse::<u16>() {
            Ok(port) if port > 0 => Some(port),
            _ => return false,
        },
    };
    let free = name == form.original
        || (!taken.contains(&name) && data.imported.iter().all(|h| h.name != name));
    if name.is_empty() || !free || !usable(address, user, port) {
        return false;
    }
    let host = &mut data.imported[at];
    name.clone_into(&mut host.name);
    address.clone_into(&mut host.address);
    host.user = (!user.is_empty()).then(|| user.to_owned());
    host.port = port;
    for list in [&mut data.favourites, &mut data.recent] {
        for entry in list.iter_mut().filter(|n| **n == form.original) {
            name.clone_into(entry);
        }
    }
    data.note(format!("imported host changed: {}", form.original));
    true
}

/// The same limits as for an import: nothing that would be read as an option,
/// another kind of connection or a password.
fn usable(address: &str, user: &str, port: Option<u16>) -> bool {
    let odd = |text: &str| text.chars().any(|c| c.is_whitespace() || c.is_control());
    if address.is_empty() || address.starts_with('-') || odd(address) || odd(user) {
        return false;
    }
    if address.starts_with("telnet://") || address.starts_with("serial:") {
        // They carry their own port and have no user.
        return user.is_empty() && port.is_none() && console_session::address(address).is_some();
    }
    let lower = address.to_ascii_lowercase();
    let special = lower.starts_with("telnet:") || lower.contains("://") || address.contains('@');
    !special && !user.starts_with('-') && !user.contains([':', '@'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> Data {
        let host = |name: &str| SavedHost {
            name: name.to_owned(),
            address: "192.0.2.1".to_owned(),
            ..SavedHost::default()
        };
        Data {
            imported: vec![host("a"), host("b")],
            favourites: vec!["a".to_owned()],
            ..Data::default()
        }
    }

    fn form(name: &str, address: &str, user: &str, port: &str) -> Form {
        Form {
            original: "a".to_owned(),
            name: name.to_owned(),
            address: address.to_owned(),
            user: user.to_owned(),
            port: port.to_owned(),
            remove: false,
            invalid: false,
        }
    }

    #[test]
    fn a_change_is_checked_and_taken() {
        let mut data = data();
        for wrong in [
            form("", "h", "", ""),
            form("b", "h", "", ""),
            form("c", "h", "", ""),
            form("a", "-oProxyCommand=x", "", ""),
            form("a", "u@h", "", ""),
            form("a", "vnc+direct://h", "", ""),
            form("a", "h", "u:secret", ""),
            form("a", "h", "", "0"),
            form("a", "telnet://h", "u", ""),
        ] {
            assert!(!apply(&mut data, &wrong, &["c"]));
        }
        assert!(data.log.is_empty());
        assert!(apply(&mut data, &form("new", " h ", "me", "2222"), &[]));
        let host = &data.imported[0];
        assert_eq!((host.name.as_str(), host.address.as_str()), ("new", "h"));
        assert_eq!((host.user.as_deref(), host.port), (Some("me"), Some(2222)));
        assert_eq!(data.favourites, ["new"]);
    }

    #[test]
    fn a_removed_host_leaves_no_favourite() {
        let mut data = data();
        let mut gone = form("a", "h", "", "");
        gone.remove = true;
        assert!(apply(&mut data, &gone, &[]));
        assert_eq!(data.imported.len(), 1);
        assert!(data.favourites.is_empty());
        assert_eq!(data.log.len(), 1);
    }
}
