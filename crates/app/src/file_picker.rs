//! Choosing a file of this computer to send, without typing its path.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use egui::{Button, Key, Label, RichText, ScrollArea, Ui};

use crate::date::date;
use crate::files_window::entry;
use crate::lang::Texts;
use crate::window::dialog;

/// Entries of one folder that are shown.
const MAX_ENTRIES: usize = 2000;

pub struct Picker {
    directory: PathBuf,
    /// Folders first.
    entries: Vec<Local>,
    selected: Option<usize>,
}

struct Local {
    name: String,
    folder: bool,
    size: Option<u64>,
    modified: Option<String>,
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
        Self {
            directory,
            entries,
            selected: None,
        }
    }

    /// Start in the home folder of this user.
    pub fn home() -> Self {
        Self::new(home())
    }

    /// Laid out as the window with the files of the server.
    pub fn show(mut self, ui: &Ui, texts: &Texts) -> Picked {
        let mut go = None;
        let mut chosen = None;
        let mut cancel = ui.input(|i| i.key_pressed(Key::Escape));
        dialog(ui, texts.files_choose_title, |ui| {
            // The same size in every folder.
            ui.set_width(540.0);
            ui.horizontal(|ui| {
                if ui.button(texts.files_up).clicked() {
                    go = self.directory.parent().map(Path::to_owned);
                }
                if ui.button(texts.files_home).clicked() {
                    go = Some(home());
                }
                if ui.button(texts.files_refresh).clicked() {
                    go = Some(self.directory.clone());
                }
                let path = self.directory.display().to_string();
                ui.add(Label::new(RichText::new(path).monospace()).truncate());
            });
            ui.separator();
            let height = ui.spacing().interact_size.y;
            ScrollArea::vertical()
                .max_height(200.0)
                .min_scrolled_height(200.0)
                .auto_shrink([false, false])
                .show_rows(ui, height, self.entries.len(), |ui, range| {
                    for index in range {
                        let local = &self.entries[index];
                        let mark = if local.folder { "/" } else { "" };
                        let name = format!("{}{mark}", local.name);
                        let marked = self.selected == Some(index);
                        let response = entry(ui, marked, name, local.size, local.modified.clone());
                        if response.clicked() {
                            self.selected = Some(index);
                        }
                        if response.double_clicked() {
                            let path = self.directory.join(&local.name);
                            if local.folder {
                                go = Some(path);
                            } else {
                                chosen = Some(path);
                            }
                        }
                    }
                    if self.entries.is_empty() {
                        ui.label(texts.files_empty);
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                let marked = self.selected.and_then(|at| self.entries.get(at));
                let folder = marked.filter(|l| l.folder).map(|l| l.name.clone());
                let file = marked.filter(|l| !l.folder).map(|l| l.name.clone());
                if ui
                    .add_enabled(folder.is_some(), Button::new(texts.files_enter))
                    .clicked()
                    && let Some(name) = folder
                {
                    go = Some(self.directory.join(name));
                }
                if ui
                    .add_enabled(file.is_some(), Button::new(texts.files_pick))
                    .clicked()
                    && let Some(name) = file
                {
                    chosen = Some(self.directory.join(name));
                }
                cancel |= ui.button(texts.cancel).clicked();
            });
        });
        match (chosen, go) {
            (Some(file), _) => Picked::Chosen(file),
            _ if cancel => Picked::Nothing,
            (None, Some(directory)) => Picked::Open(Self::new(directory)),
            (None, None) => Picked::Open(self),
        }
    }
}

fn home() -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    home.map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// Without the hidden ones; nothing for a folder that cannot be read.
fn list(directory: &Path) -> Vec<Local> {
    let mut entries: Vec<Local> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|found| {
            let name = found.file_name().into_string().ok()?;
            if name.starts_with('.') {
                return None;
            }
            // Of what a link points at.
            let meta = std::fs::metadata(found.path()).ok();
            let folder = meta.as_ref().is_some_and(std::fs::Metadata::is_dir);
            let since = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok());
            Some(Local {
                name,
                folder,
                size: meta.filter(|m| m.is_file()).map(|m| m.len()),
                modified: since.map(|since| date(since.as_secs())),
            })
        })
        .take(MAX_ENTRIES)
        .collect();
    entries.sort_by(|a, b| (!a.folder, &a.name).cmp(&(!b.folder, &b.name)));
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
        let names: Vec<String> = list(&dir).into_iter().map(|local| local.name).collect();
        assert_eq!(names, ["sub", "a", "b"]);
        std::fs::remove_dir_all(dir).expect("remove");
    }
}
