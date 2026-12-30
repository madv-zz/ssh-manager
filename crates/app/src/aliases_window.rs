//! The window that switches command aliases on and edits them.

use egui::{Grid, ScrollArea, TextEdit, Ui, Window};

use crate::aliases::{Alias, Aliases};
use crate::confirm::Removal;
use crate::lang::Texts;

#[derive(Default)]
pub struct AliasesWindow {
    pub open: bool,
    /// Edited since it was last saved.
    edited: bool,
    removal: Removal<usize>,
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
            [1260.0, 560.0],
            Window::new(texts.aliases)
                .collapsible(false)
                .default_width(1220.0),
            Some(&mut open),
            |ui| {
                ui.label(texts.aliases_explain);
                save |= ui.checkbox(&mut aliases.on, texts.aliases_on).changed();
                // Room for the buttons below the list.
                let height = (ui.available_height() - 50.0).max(320.0);
                ScrollArea::vertical().max_height(height).show(ui, |ui| {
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
        // As wide as the longest starter command where there is room; 18 is
        // the height of a line the library has.
        let scale = ui.spacing().interact_size.y / 18.0;
        // Besides the five commands: what was typed, the button and the gaps.
        let room = (ui.available_width() - 200.0 * scale) / 5.0;
        let wide = room.clamp(120.0, 178.0 * scale);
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
                    let width = if column == 0 { 87.0 * scale } else { wide };
                    // A field in a grid takes the width of its column, unless
                    // the size is given.
                    let size = [width, ui.spacing().interact_size.y];
                    let response = ui
                        .add_sized(size, TextEdit::singleline(field))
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
                    self.removal.ask(index, alias.name.clone());
                }
                ui.end_row();
            }
        });
        if let Some((index, name)) = self.removal.confirm(ui, texts)
            && aliases.list.get(index).is_some_and(|a| a.name == name)
        {
            aliases.list.remove(index);
            save = true;
        }
        save
    }
}
