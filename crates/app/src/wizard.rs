//! The first start, step by step. No host is read or imported before the user
//! chooses it, and every step can be passed by. Connecting uses the user's
//! `known_hosts` files, default key files and SSH agent in any case.

use egui::{Key, Modifiers, ThemePreference, Ui};

use crate::lang::{Texts, fill};
use crate::prefs::{Language, Prefs, Profile, TextSize};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    Look,
    /// Shown by the gate, which makes or opens the vault.
    Vault,
    Program,
    Hosts,
    Summary,
}

impl Step {
    const ALL: [Self; 5] = [
        Self::Look,
        Self::Vault,
        Self::Program,
        Self::Hosts,
        Self::Summary,
    ];
}

/// Where the user wants to take hosts from. Nothing is ticked beforehand.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Sources {
    pub ssh_config: bool,
    pub import: bool,
    pub netbox: bool,
    pub shared: bool,
}

#[derive(Debug)]
pub struct Wizard {
    pub step: Step,
    pub sources: Sources,
    /// A vault that was there before, without a choice about hosts: only that
    /// is asked.
    pub only_hosts: bool,
}

pub enum Outcome {
    /// Still busy.
    Busy,
    /// Apply what was chosen.
    Finish,
    /// Left before the end: nothing more is chosen.
    Skipped,
}

/// The line that says where in the setup this is.
pub fn heading(ui: &mut Ui, texts: &Texts, step: Step) {
    let number = Step::ALL.iter().position(|s| *s == step).unwrap_or(0) + 1;
    ui.weak(fill(
        texts.wizard_step,
        &[&number.to_string(), &Step::ALL.len().to_string()],
    ));
}

impl Wizard {
    pub fn new() -> Self {
        Self {
            step: Step::Look,
            sources: Sources::default(),
            only_hosts: false,
        }
    }

    pub fn only_hosts() -> Self {
        Self {
            step: Step::Hosts,
            only_hosts: true,
            ..Self::new()
        }
    }

    /// Draw the step; `stored` tells whether there is an open vault.
    pub fn ui(&mut self, ui: &mut Ui, prefs: &mut Prefs, stored: bool) -> Outcome {
        let texts = prefs.texts();
        if !self.only_hosts {
            heading(ui, texts, self.step);
        }
        match self.step {
            Step::Look => look(ui, prefs),
            // The gate draws this one.
            Step::Vault => {}
            Step::Program => program(ui, prefs),
            Step::Hosts => self.hosts(ui, texts, stored),
            Step::Summary => self.summary(ui, prefs, stored),
        }
        ui.add_space(12.0);
        let mut outcome = Outcome::Busy;
        ui.horizontal(|ui| {
            // The vault step cannot be gone back into.
            let back = match self.step {
                Step::Hosts if !self.only_hosts => Some(Step::Program),
                Step::Summary => Some(Step::Hosts),
                _ => None,
            };
            if let Some(back) = back
                && ui.button(texts.wizard_back).clicked()
            {
                self.step = back;
            }
            let last = self.step == Step::Summary || self.only_hosts;
            let next = if last {
                texts.wizard_finish
            } else {
                texts.wizard_next
            };
            if ui.button(next).clicked() {
                match self.step {
                    _ if last => outcome = Outcome::Finish,
                    Step::Look => self.step = Step::Vault,
                    Step::Vault => {}
                    Step::Program => self.step = Step::Hosts,
                    Step::Hosts | Step::Summary => self.step = Step::Summary,
                }
            }
            if ui.button(texts.wizard_skip).clicked()
                || ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
            {
                outcome = Outcome::Skipped;
            }
        });
        outcome
    }

    fn hosts(&mut self, ui: &mut Ui, texts: &Texts, stored: bool) {
        ui.heading(texts.wizard_hosts);
        ui.label(texts.wizard_hosts_explain);
        ui.checkbox(&mut self.sources.ssh_config, texts.wizard_ssh_config);
        // These are kept in the vault.
        ui.add_enabled_ui(stored, |ui| {
            ui.checkbox(&mut self.sources.import, texts.import_title);
            ui.checkbox(&mut self.sources.netbox, "NetBox");
            ui.checkbox(&mut self.sources.shared, texts.shared_title);
        });
        if !stored {
            ui.weak(texts.wizard_needs_vault);
        }
    }

    fn summary(&self, ui: &mut Ui, prefs: &Prefs, stored: bool) {
        let texts = prefs.texts();
        ui.heading(texts.wizard_summary);
        ui.label(if stored {
            texts.wizard_stored
        } else {
            texts.wizard_not_stored
        });
        ui.label(format!(
            "{}: {}",
            texts.keys_and_mouse,
            prefs.profile.name()
        ));
        ui.label(if self.sources.ssh_config {
            texts.wizard_config_read
        } else {
            texts.wizard_config_not_read
        });
        let chosen = [
            (self.sources.import, texts.import_title),
            (self.sources.netbox, "NetBox"),
            (self.sources.shared, texts.shared_title),
        ];
        for (_, name) in chosen.iter().filter(|(on, _)| *on && stored) {
            ui.label(fill(texts.wizard_opens, &[name]));
        }
    }
}

impl Default for Wizard {
    fn default() -> Self {
        Self::new()
    }
}

fn look(ui: &mut Ui, prefs: &mut Prefs) {
    let texts = prefs.texts();
    ui.heading(texts.wizard_look);
    ui.horizontal(|ui| {
        ui.label(texts.language);
        for language in Language::ALL {
            ui.selectable_value(&mut prefs.language, language, language.name());
        }
    });
    ui.horizontal(|ui| {
        ui.label(texts.theme);
        for (theme, name) in [
            (ThemePreference::System, texts.theme_system),
            (ThemePreference::Light, texts.theme_light),
            (ThemePreference::Dark, texts.theme_dark),
        ] {
            ui.selectable_value(&mut prefs.theme, theme, name);
        }
    });
    ui.horizontal(|ui| {
        ui.label(texts.text_size);
        for size in TextSize::ALL {
            ui.selectable_value(&mut prefs.text_size, size, size.name(texts));
        }
    });
    ui.add_space(8.0);
    ui.monospace("admin@switch1:~$ show interfaces status");
}

fn program(ui: &mut Ui, prefs: &mut Prefs) {
    let texts = prefs.texts();
    ui.heading(texts.profile_title);
    ui.label(texts.profile_explain);
    ui.horizontal(|ui| {
        for profile in Profile::ALL {
            ui.selectable_value(&mut prefs.profile, profile, profile.name());
        }
    });
}
