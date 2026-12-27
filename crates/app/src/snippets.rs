//! Commands kept for later, with fields written as `{{name}}`. They only ever
//! go into the line panel; nothing is sent from here.

use egui::{TextEdit, Ui, Window};

use crate::lang::Texts;
use crate::storage::{Data, Snippet};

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
    /// The command being filled in, with a value per field.
    filling: Option<(usize, Vec<String>)>,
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
        Window::new(texts.commands)
            .open(&mut open)
            .collapsible(false)
            .show(ui.ctx(), |ui| {
                self.list(ui, data, texts, &mut outcome);
                self.fill_in(ui, data, texts, &mut outcome);
                ui.separator();
                self.add(ui, data, texts, &mut outcome);
            });
        self.open = open && outcome.chosen.is_none();
        outcome
    }

    fn list(&mut self, ui: &mut Ui, data: &mut Data, texts: &Texts, outcome: &mut Outcome) {
        let mut delete = None;
        for (index, snippet) in data.snippets.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui
                    .button(&snippet.name)
                    .on_hover_text(&snippet.text)
                    .clicked()
                {
                    let count = fields(&snippet.text).len();
                    if count == 0 {
                        outcome.chosen = Some(snippet.text.clone());
                    } else {
                        self.filling = Some((index, vec![String::new(); count]));
                    }
                }
                if ui.small_button(texts.delete).clicked() {
                    delete = Some(index);
                }
            });
        }
        if let Some(index) = delete {
            data.snippets.remove(index);
            self.filling = None;
            outcome.changed = true;
        }
    }

    fn fill_in(&mut self, ui: &mut Ui, data: &Data, texts: &Texts, outcome: &mut Outcome) {
        let Some((index, values)) = &mut self.filling else {
            return;
        };
        let Some(snippet) = data.snippets.get(*index) else {
            return;
        };
        ui.separator();
        let names = fields(&snippet.text);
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
            outcome.chosen = Some(filled(&snippet.text, &pairs));
            self.filling = None;
        }
    }

    fn add(&mut self, ui: &mut Ui, data: &mut Data, texts: &Texts, outcome: &mut Outcome) {
        ui.add(TextEdit::singleline(&mut self.new.name).hint_text(texts.command_name));
        ui.add(TextEdit::multiline(&mut self.new.text).hint_text(texts.command_text));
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
