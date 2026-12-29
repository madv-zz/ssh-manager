//! Choosing a file of this computer to send, without typing its path.

use std::path::{Path, PathBuf};

use egui::{Key, ScrollArea, Ui};

use crate::lang::Texts;
use crate::window::dialog;

/// Entries of one folder that are shown.
const MAX_ENTRIES: usize = 2000;

pub struct Picker {
    directory: PathBuf,
    /// Name and whether it is a folder; folders first.
    entries: Vec<(String, bool)>,
}

/// What became of the question.
pub enum Picked {
    Open(Picker),
    Chosen(PathBuf),
    Nothing,
}

impl Picker {
    pub fn new(directory: PathBuf) -> Self {
        let entries = list(&directory);
        Self { directory, entries }
    }

    /// Start in the home folder of this user.
    pub fn home() -> Self {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
        Self::new(home.map_or_else(|| PathBuf::from("/"), PathBuf::from))
    }

    pub fn show(self, ui: &Ui, texts: &Texts) -> Picked {
        let mut go = None;
        let mut chosen = None;
        let mut cancel = ui.input(|i| i.key_pressed(Key::Escape));
        dialog(ui, texts.files_choose_title, |ui| {
            // The same size in every folder.
            ui.set_width(440.0);
            ui.horizontal(|ui| {
                if ui.button(texts.files_up).clicked() {
                    go = self.directory.parent().map(Path::to_owned);
                }
                ui.monospace(self.directory.display().to_string());
            });
            ScrollArea::vertical()
                .max_height(280.0)
                .min_scrolled_height(280.0)
                .auto_shrink(false)
                .show(ui, |ui| {
                    for (name, folder) in &self.entries {
                        let label = if *folder {
                            format!("{name}/")
                        } else {
                            name.clone()
                        };
                        if ui.selectable_label(false, label).clicked() {
                            let path = self.directory.join(name);
                            if *folder {
                                go = Some(path);
                            } else {
                                chosen = Some(path);
                            }
                        }
                    }
                });
            cancel |= ui.button(texts.cancel).clicked();
        });
        match (chosen, go) {
            (Some(file), _) => Picked::Chosen(file),
            _ if cancel => Picked::Nothing,
            (None, Some(directory)) => Picked::Open(Self::new(directory)),
            (None, None) => Picked::Open(self),
        }
    }
}

/// Without the hidden ones; nothing for a folder that cannot be read.
fn list(directory: &Path) -> Vec<(String, bool)> {
    let mut entries: Vec<(String, bool)> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let folder = entry.path().is_dir();
            (!name.starts_with('.')).then_some((name, folder))
        })
        .take(MAX_ENTRIES)
        .collect();
    entries.sort_by(|a, b| (!a.1, &a.0).cmp(&(!b.1, &b.0)));
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_come_first_and_hidden_files_are_left_out() {
        let dir = std::env::temp_dir().join(format!("picker-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).expect("directory");
        for name in ["b", "a", ".secret"] {
            std::fs::write(dir.join(name), b"x").expect("file");
        }
        let names: Vec<String> = list(&dir).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["sub", "a", "b"]);
        std::fs::remove_dir_all(dir).expect("remove");
    }
}
