//! The profiles: add, change, remove and put in order.

use egui::{ComboBox, Response, TextEdit, Ui, Window};
use linesender::Vendor;

use crate::lang::{Texts, fill};
use crate::profiles::{HostProfile, bare};
use crate::sidebar::HostEntry;
use crate::storage::Data;

#[derive(Default)]
pub struct ProfilesWindow {
    pub open: bool,
    form: HostProfile,
    /// The profile in the form; `None`: a new one.
    editing: Option<usize>,
    /// The profile that is deleted on a second click.
    deleting: Option<usize>,
}

enum Do {
    Edit(usize),
    Delete(usize),
    /// Change places with the next one.
    Swap(usize),
}

impl ProfilesWindow {
    /// Returns true when the profiles changed. `hosts` is the list the form
    /// counts in.
    pub fn show(&mut self, ui: &Ui, data: &mut Data, hosts: &[HostEntry], texts: &Texts) -> bool {
        let mut open = self.open;
        let mut changed = false;
        crate::detach::show(
            ui,
            "profiles",
            texts.profiles,
            [640.0, 560.0],
            Window::new(texts.profiles).collapsible(false),
            Some(&mut open),
            |ui| {
                egui::ScrollArea::vertical()
                    .max_height(420.0)
                    .show(ui, |ui| {
                        ui.label(texts.profiles_explain);
                        changed |= self.list(ui, data, texts);
                        ui.separator();
                        changed |= self.form(ui, data, hosts, texts);
                    });
            },
        );
        if !open {
            *self = Self::default();
        }
        self.open = open;
        changed
    }

    fn list(&mut self, ui: &mut Ui, data: &mut Data, texts: &Texts) -> bool {
        let mut asked = None;
        let last = data.profiles.len().saturating_sub(1);
        if data.profiles.is_empty() {
            ui.label(texts.no_profiles);
        }
        for (index, profile) in data.profiles.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.strong(&profile.name);
                if ui
                    .add_enabled(index > 0, egui::Button::new(texts.profile_up))
                    .clicked()
                {
                    asked = Some(Do::Swap(index - 1));
                }
                if ui
                    .add_enabled(index < last, egui::Button::new(texts.profile_down))
                    .clicked()
                {
                    asked = Some(Do::Swap(index));
                }
                if ui.button(texts.profile_change).clicked() {
                    asked = Some(Do::Edit(index));
                }
                let label = if self.deleting == Some(index) {
                    texts.really_delete
                } else {
                    texts.delete
                };
                if ui.button(label).clicked() {
                    asked = Some(Do::Delete(index));
                }
            });
        }
        match asked {
            None => false,
            Some(Do::Edit(index)) => {
                self.form = data.profiles[index].clone();
                self.editing = Some(index);
                self.deleting = None;
                false
            }
            Some(Do::Delete(index)) if self.deleting != Some(index) => {
                self.deleting = Some(index);
                false
            }
            Some(Do::Delete(index)) => {
                let name = data.profiles.remove(index).name;
                data.note(format!("profile removed: {name}"));
                self.clear();
                true
            }
            Some(Do::Swap(index)) => {
                data.profiles.swap(index, index + 1);
                data.note("profile order changed");
                self.clear();
                true
            }
        }
    }

    fn clear(&mut self) {
        self.form = HostProfile::default();
        self.editing = None;
        self.deleting = None;
    }

    fn form(&mut self, ui: &mut Ui, data: &mut Data, hosts: &[HostEntry], texts: &Texts) -> bool {
        let form = &mut self.form;
        egui::Grid::new("profile form").show(ui, |ui| {
            field(ui, texts.profile_name, &mut form.name, "");
            field(ui, texts.profile_hosts, &mut form.hosts, "sw-*, *-core*");
            field(ui, texts.profile_tag, &mut form.tag, "");
            field(ui, texts.profile_user, &mut form.user, "");
            let keys: Vec<&str> = data.keys.iter().map(|k| k.name.as_str()).collect();
            choice(ui, texts.profile_key, &mut form.key, &keys, texts);
            let devices = Vendor::ALL.map(Vendor::name);
            choice(ui, texts.profile_device, &mut form.device, &devices, texts);
        });
        let count = hosts
            .iter()
            .filter(|h| form.matches(&[&h.name, &bare(&h.address)], &h.tag))
            .count();
        ui.label(fill(texts.profile_matches, &[&count.to_string()]));
        let complete = !form.name.trim().is_empty()
            && !(form.hosts.trim().is_empty() && form.tag.trim().is_empty());
        let mut keep = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            let label = match self.editing {
                Some(_) => texts.profile_save,
                None => texts.add,
            };
            keep = ui.add_enabled(complete, egui::Button::new(label)).clicked();
            if self.editing.is_some() {
                cancel = ui.button(texts.cancel).clicked();
            }
        });
        if cancel {
            self.clear();
        }
        if !keep {
            return false;
        }
        let mut profile = self.form.clone();
        for text in [
            &mut profile.name,
            &mut profile.hosts,
            &mut profile.tag,
            &mut profile.user,
        ] {
            *text = text.replace(char::is_control, " ").trim().to_owned();
        }
        match self.editing.filter(|&at| at < data.profiles.len()) {
            Some(at) => {
                data.note(format!("profile changed: {}", profile.name));
                data.profiles[at] = profile;
            }
            None => {
                data.note(format!("profile added: {}", profile.name));
                data.profiles.push(profile);
            }
        }
        self.clear();
        true
    }
}

fn field(ui: &mut Ui, title: &str, value: &mut String, hint: &str) {
    let label = ui.label(title);
    ui.add(TextEdit::singleline(value).hint_text(hint))
        .labelled_by(label.id);
    ui.end_row();
}

/// One of `values`, or none. A value that is gone stays shown.
fn choice(ui: &mut Ui, title: &str, value: &mut String, values: &[&str], texts: &Texts) {
    let label = ui.label(title);
    let shown = if value.is_empty() {
        texts.profile_none.to_owned()
    } else {
        value.clone()
    };
    let response: Response = ComboBox::from_id_salt(title)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            ui.selectable_value(value, String::new(), texts.profile_none);
            for &one in values {
                ui.selectable_value(value, one.to_owned(), one);
            }
        })
        .response;
    response.labelled_by(label.id);
    ui.end_row();
}
