//! Commands kept for later, personal and shared, with fields written as
//! `{{name}}`. They only ever go into the line panel; nothing is sent from here.

use egui::{TextEdit, Ui, Window};

use crate::confirm::Removal;
use crate::lang::Texts;
use crate::shared_commands::SharedPanel;
use crate::storage::{Data, Snippet};
use crate::window::named;

/// The names of the fields, each once, in order of appearance.
pub fn fields(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for part in text.split("{{").skip(1) {
        if let Some((name, _)) = part.split_once("}}")
            && is_name(name)
            && !found.contains(&name)
        {
            found.push(name);
        }
    }
    found
}

/// `text` with every field replaced by its value, in one pass, so that a value
/// with braces stays as typed.
pub fn filled(text: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let value = after.split_once("}}").and_then(|(name, tail)| {
            let (_, value) = values.iter().find(|(n, _)| *n == name)?;
            Some((value, tail))
        });
        out.push_str(&rest[..start]);
        if let Some((value, tail)) = value {
            // A value is one piece of a line, never a line of its own.
            out.extend(value.chars().filter(|c| !c.is_control()));
            rest = tail;
        } else {
            out.push('{');
            rest = &rest[start + 1..];
        }
    }
    out.push_str(rest);
    out
}

fn is_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['{', '}', '\n'])
}

#[derive(Default)]
pub struct SnippetsWindow {
    pub open: bool,
    new: Snippet,
    /// The text being filled in, with a value per field.
    filling: Option<(String, Vec<String>)>,
    removal: Removal<usize>,
    pub shared: SharedPanel,
}

/// What happened in the window.
#[derive(Default)]
pub struct Outcome {
    /// The data changed and has to be saved.
    pub changed: bool,
    /// Text for the line panel.
    pub chosen: Option<String>,
}

impl SnippetsWindow {
    pub fn show(&mut self, ui: &Ui, data: &mut Data, texts: &Texts) -> Outcome {
        let mut outcome = Outcome::default();
        let mut open = self.open;
        crate::detach::show(
            ui,
            "commands",
            texts.commands,
            [520.0, 560.0],
            Window::new(texts.commands).collapsible(false).vscroll(true),
            Some(&mut open),
            |ui| {
                self.list(ui, data, texts, &mut outcome);
                self.shared_list(ui, data, texts, &mut outcome);
                self.fill_in(ui, texts, &mut outcome);
                if !data.snippets.is_empty() {
                    ui.separator();
                }
                self.add(ui, data, texts, &mut outcome);
                ui.separator();
                ui.collapsing(texts.shared_commands, |ui| {
                    if self.shared.ui(ui, data, texts) {
                        // What was being filled in may be gone or changed.
                        self.filling = None;
                        outcome.changed = true;
                    }
                });
            },
        );
        self.open = open && outcome.chosen.is_none();
        outcome
    }

    fn list(&mut self, ui: &mut Ui, data: &mut Data, texts: &Texts, outcome: &mut Outcome) {
        for (index, snippet) in data.snippets.iter().enumerate() {
            ui.horizontal(|ui| {
                self.button(ui, snippet, outcome);
                if ui.small_button(texts.delete).clicked() {
                    self.removal.ask(index, snippet.name.clone());
                }
            });
        }
        if let Some((index, name)) = self.removal.confirm(ui, texts)
            && data.snippets.get(index).is_some_and(|s| s.name == name)
        {
            data.snippets.remove(index);
            self.filling = None;
            outcome.changed = true;
        }
    }

    /// The accepted shared commands; they change only through their file.
    fn shared_list(&mut self, ui: &mut Ui, data: &Data, texts: &Texts, outcome: &mut Outcome) {
        let shared = &data.shared_commands.accepted;
        if shared.is_empty() {
            return;
        }
        ui.strong(texts.shared_commands);
        for snippet in shared {
            self.button(ui, snippet, outcome);
        }
    }

    fn button(&mut self, ui: &mut Ui, snippet: &Snippet, outcome: &mut Outcome) {
        if ui
            .button(&snippet.name)
            .on_hover_text(&snippet.text)
            .clicked()
        {
            let count = fields(&snippet.text).len();
            if count == 0 {
                outcome.chosen = Some(snippet.text.clone());
            } else {
                self.filling = Some((snippet.text.clone(), vec![String::new(); count]));
            }
        }
    }

    fn fill_in(&mut self, ui: &mut Ui, texts: &Texts, outcome: &mut Outcome) {
        let Some((text, values)) = &mut self.filling else {
            return;
        };
        ui.separator();
        let names = fields(text);
        for (name, value) in names.iter().zip(values.iter_mut()) {
            ui.horizontal(|ui| {
                let label = ui.label(*name);
                ui.text_edit_singleline(value).labelled_by(label.id);
            });
        }
        if ui.button(texts.use_command).clicked() {
            let pairs: Vec<(&str, &str)> = names
                .iter()
                .copied()
                .zip(values.iter().map(String::as_str))
                .collect();
            outcome.chosen = Some(filled(text, &pairs));
            self.filling = None;
        }
    }

    fn add(&mut self, ui: &mut Ui, data: &mut Data, texts: &Texts, outcome: &mut Outcome) {
        named(
            ui,
            texts.command_name,
            TextEdit::singleline(&mut self.new.name),
        );
        named(
            ui,
            texts.command_text,
            TextEdit::multiline(&mut self.new.text),
        );
        let complete = !self.new.name.trim().is_empty() && !self.new.text.trim().is_empty();
        if ui
            .add_enabled(complete, egui::Button::new(texts.add))
            .clicked()
        {
            data.snippets.push(std::mem::take(&mut self.new));
            outcome.changed = true;
        }
    }
}
