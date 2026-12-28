//! The window that switches command aliases on and edits them.

use egui::{Grid, ScrollArea, TextEdit, Ui, Window};

use crate::aliases::{Alias, Aliases};
use crate::lang::Texts;

#[derive(Default)]
pub struct AliasesWindow {
    pub open: bool,
    /// Edited since it was last saved.
    edited: bool,
}

impl AliasesWindow {
    /// Returns whether the aliases have to be saved.
    pub fn show(&mut self, ui: &Ui, aliases: &mut Aliases, texts: &Texts) -> bool {
        let mut open = self.open;
        let mut save = false;
        crate::detach::show(
            ui,
            "aliases",
            texts.aliases,
            [860.0, 560.0],
            Window::new(texts.aliases)
                .collapsible(false)
                .default_width(820.0),
            Some(&mut open),
            |ui| {
                ui.label(texts.aliases_explain);
                save |= ui.checkbox(&mut aliases.on, texts.aliases_on).changed();
                ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    save |= self.list(ui, aliases, texts);
                });
                ui.horizontal(|ui| {
                    if ui.button(texts.add).clicked() {
                        aliases.list.push(Alias::default());
                        save = true;
                    }
                    if ui.button(texts.aliases_restore).clicked() {
                        aliases.restore_starter();
                        save = true;
                    }
                });
            },
        );
        self.open = open;
        // Closing may come before a field gave up the keyboard.
        save |= self.edited && !open;
        if save {
            self.edited = false;
        }
        save
    }

    fn list(&mut self, ui: &mut Ui, aliases: &mut Aliases, texts: &Texts) -> bool {
        let mut save = false;
        let mut delete = None;
        Grid::new("aliases").striped(true).show(ui, |ui| {
            let names = [
                texts.alias_typed,
                "Huawei",
                "H3C",
                "Cisco",
                "Juniper",
                "Linux",
            ];
            let heads = names.map(|name| ui.strong(name).id);
            ui.end_row();
            for (index, alias) in aliases.list.iter_mut().enumerate() {
                let fields = [
                    &mut alias.name,
                    &mut alias.huawei,
                    &mut alias.h3c,
                    &mut alias.cisco,
                    &mut alias.juniper,
                    &mut alias.linux,
                ];
                for (column, (field, head)) in fields.into_iter().zip(heads).enumerate() {
                    let width = if column == 0 { 90.0 } else { 120.0 };
                    let response = ui
                        .add(TextEdit::singleline(field).desired_width(width))
                        .labelled_by(head);
                    if response.changed() {
                        // Nothing in an alias may act as a key of its own.
                        field.retain(|c| !c.is_control());
                        self.edited = true;
                    }
                    if response.lost_focus() && self.edited {
                        *field = field.trim().to_owned();
                        save = true;
                    }
                }
                if ui.small_button(texts.delete).clicked() {
                    delete = Some(index);
                }
                ui.end_row();
            }
        });
        if let Some(index) = delete {
            aliases.list.remove(index);
            save = true;
        }
        save
    }
}
