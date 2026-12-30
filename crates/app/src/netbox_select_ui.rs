//! The choice of what to import, inside the window of NetBox.

use std::collections::BTreeSet;

use egui::{ScrollArea, TextEdit, Ui};

use crate::lang::{Texts, fill};
use crate::netbox_select::{By, Fetched, Selection};
use crate::netbox_tree;

/// The longest text of patterns.
const MAX_PATTERNS: usize = 1024;

#[derive(Default)]
pub struct Panel {
    by: By,
}

/// What happened in the panel.
#[derive(Default)]
pub struct Shown {
    /// Other hosts may be selected now.
    pub changed: bool,
    /// The vault has to be written: not on every key that is typed.
    pub store: bool,
}

fn name(by: By, texts: &Texts) -> &'static str {
    match by {
        By::Role => texts.netbox_by_role,
        By::SiteGroup => texts.netbox_by_site_group,
        By::Region => texts.netbox_by_region,
        By::Site => texts.netbox_by_site,
        By::Tag => texts.netbox_by_tag,
        By::Manufacturer => texts.netbox_by_manufacturer,
    }
}

/// Before a fetch: that there is a selection, and a way to drop it.
pub fn stored(ui: &mut Ui, selection: &mut Selection, texts: &Texts) -> bool {
    ui.label(texts.netbox_selection_stored);
    let clear = ui.button(texts.netbox_selection_clear).clicked();
    if clear {
        *selection = Selection::default();
    }
    clear
}

impl Panel {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        selection: &mut Selection,
        fetched: &Fetched,
        texts: &Texts,
    ) -> Shown {
        let before = selection.clone();
        let mut shown = Shown::default();
        let selected = fetched.count(selection).to_string();
        let all = fetched.hosts().count().to_string();
        ui.label(fill(texts.netbox_selected, &[&selected, &all]));
        egui::CollapsingHeader::new(texts.netbox_selection)
            // Closed: the changes keep their room.
            .default_open(false)
            .show(ui, |ui| {
                ui.weak(texts.netbox_selection_explain);
                ui.horizontal_wrapped(|ui| {
                    for by in By::ALL {
                        ui.selectable_value(&mut self.by, by, name(by, texts));
                    }
                });
                self.values(ui, selection, fetched, texts);
                let label = ui.label(texts.netbox_device_names);
                let field = TextEdit::singleline(&mut selection.device_names)
                    .char_limit(MAX_PATTERNS)
                    .hint_text(fetched.example().unwrap_or("*-core*, *-ups*"));
                shown.store |= ui.add(field).labelled_by(label.id).lost_focus();
                let clear = egui::Button::new(texts.netbox_selection_clear);
                if ui.add_enabled(!selection.is_empty(), clear).clicked() {
                    *selection = Selection::default();
                    shown.store = true;
                }
            });
        shown.changed = *selection != before;
        // Ticks are kept at once; typed text when the field is left.
        shown.store |= selection.include != before.include || selection.exclude != before.exclude;
        shown
    }

    /// One line per value of the chosen kind, also for rules about values
    /// that are no longer there.
    fn values(&self, ui: &mut Ui, selection: &mut Selection, fetched: &Fetched, texts: &Texts) {
        let by = self.by;
        let counts = fetched.counts(by);
        let ruled = selection.include.get(by).iter();
        let values: BTreeSet<String> = ruled
            .chain(selection.exclude.get(by))
            .chain(counts.into_iter().flat_map(|c| c.keys()))
            .cloned()
            .collect();
        // Site names can be mere numbers.
        let sites = (by == By::Site).then(|| netbox_tree::site_labels(fetched.hosts()));
        let height = ui.spacing().interact_size.y;
        ScrollArea::vertical()
            .id_salt("netbox values")
            .max_height(120.0)
            .auto_shrink([false, true])
            .show_rows(ui, height, values.len(), |ui, visible| {
                for value in values.iter().skip(visible.start).take(visible.len()) {
                    let count = counts.and_then(|c| c.get(value)).copied().unwrap_or(0);
                    let shown = sites.as_ref().and_then(|s| s.get(value.as_str()));
                    let shown = shown.map_or(value.as_str(), String::as_str);
                    ui.horizontal(|ui| {
                        let mut ticked = selection.include.get(by).contains(value);
                        if ui
                            .checkbox(&mut ticked, format!("{shown} ({count})"))
                            .changed()
                        {
                            if ticked {
                                selection.include.get_mut(by).insert(value.clone());
                                selection.exclude.get_mut(by).remove(value);
                            } else {
                                selection.include.get_mut(by).remove(value);
                            }
                        }
                        let out = selection.exclude.get(by).contains(value);
                        if ui.selectable_label(out, texts.netbox_leave_out).clicked() {
                            if out {
                                selection.exclude.get_mut(by).remove(value);
                            } else {
                                selection.exclude.get_mut(by).insert(value.clone());
                                selection.include.get_mut(by).remove(value);
                            }
                        }
                    });
                }
            });
    }
}
