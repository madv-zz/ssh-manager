//! Choosing a file or folder of this computer without typing its path; the
//! same everywhere a path is asked for.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use egui::{Button, Key, Label, Modifiers, Response, RichText, ScrollArea, TextEdit, Ui};

use crate::date::date;
use crate::files_window::entry;
use crate::lang::Texts;
use crate::window::dialog;

/// Entries of one folder that are shown.
const MAX_ENTRIES: usize = 2000;
/// How wide a path field is.
const FIELD: f32 = 260.0;

/// What a path field asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    /// A file that is there.
    File,
    Folder,
    /// A file, or a folder of them.
    Either,
    /// A file to make, under this name in the chosen folder.
    New(&'static str),
}

/// The button next to a path field, and the question it opens.
#[derive(Default)]
pub struct Chooser {
    picker: Option<Picker>,
}

impl Chooser {
    pub fn is_open(&self) -> bool {
        self.picker.is_some()
    }

    /// The one way a path is asked for: its name, the field and the button.
    /// Call it inside a row, so that a button that acts on it can follow.
    pub fn field(
        &mut self,
        ui: &mut Ui,
        label: &str,
        path: &mut String,
        want: Want,
        texts: &Texts,
    ) -> Response {
        let label = ui.label(label);
        let field = ui
            .add(TextEdit::singleline(path).desired_width(FIELD))
            .labelled_by(label.id);
        self.button(ui, path, want, texts);
        field
    }

    /// The button. True when `path` was just chosen; typing it stays possible.
    fn button(&mut self, ui: &mut Ui, path: &mut String, want: Want, texts: &Texts) -> bool {
        if ui.button(texts.files_choose).clicked() {
            self.picker = Some(Picker::beside(path, want));
        }
        let Some(picker) = self.picker.take() else {
            return false;
        };
        match picker.show(ui, texts) {
            Picked::Open(picker) => self.picker = Some(picker),
            Picked::Chosen(chosen) => {
                *path = chosen.display().to_string();
                return true;
            }
            Picked::Nothing => {}
        }
        false
    }
}

pub struct Picker {
    want: Want,
    /// Files and folders whose name starts with a dot.
    hidden: bool,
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
    fn new(directory: PathBuf, want: Want, hidden: bool) -> Self {
        let entries = list(&directory, hidden);
        Self {
            want,
            hidden,
            directory,
            entries,
            selected: None,
        }
    }

    /// Start where `path` points, else in the home folder of this user.
    fn beside(path: &str, want: Want) -> Self {
        let typed = Path::new(path.trim());
        let near = [Some(typed), typed.parent()]
            .into_iter()
            .flatten()
            .find(|p| p.is_absolute() && p.is_dir());
        Self::new(near.map_or_else(home, Path::to_owned), want, false)
    }

    /// Laid out as the window with the files of the server.
    pub fn show(mut self, ui: &Ui, texts: &Texts) -> Picked {
        let mut go = None;
        let mut chosen = None;
        let mut cancel = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let mut hidden = self.hidden;
        let title = if self.want == Want::File || self.want == Want::Either {
            texts.choose_file_title
        } else {
            texts.choose_folder_title
        };
        // Some windows are narrow.
        let width = (ui.ctx().content_rect().width() - 40.0).min(540.0);
        dialog(ui, title, |ui| {
            // The same size in every folder.
            ui.set_width(width);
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
            ui.checkbox(&mut hidden, texts.choose_hidden);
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
                            } else if matches!(self.want, Want::File | Want::Either) {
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
                if matches!(self.want, Want::File | Want::Either)
                    && ui
                        .add_enabled(file.is_some(), Button::new(texts.files_pick))
                        .clicked()
                    && let Some(name) = &file
                {
                    chosen = Some(self.directory.join(name));
                }
                if self.want != Want::File && ui.button(texts.choose_this_folder).clicked() {
                    // The marked folder, else the one shown.
                    let marked = self.selected.and_then(|at| self.entries.get(at));
                    let folder = match marked.filter(|l| l.folder) {
                        Some(local) => self.directory.join(&local.name),
                        None => self.directory.clone(),
                    };
                    chosen = Some(match self.want {
                        Want::New(name) => folder.join(name),
                        _ => folder,
                    });
                }
                cancel |= ui.button(texts.cancel).clicked();
            });
        });
        match (chosen, go) {
            (Some(file), _) => Picked::Chosen(file),
            _ if cancel => Picked::Nothing,
            (None, Some(directory)) => Picked::Open(Self::new(directory, self.want, hidden)),
            (None, None) if hidden != self.hidden => {
                Picked::Open(Self::new(self.directory, self.want, hidden))
            }
            (None, None) => Picked::Open(self),
        }
    }
}

fn home() -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    home.map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// With the hidden ones only when asked; nothing for a folder that cannot be read.
fn list(directory: &Path, hidden: bool) -> Vec<Local> {
    let mut entries: Vec<Local> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|found| {
            let name = found.file_name().into_string().ok()?;
            if !hidden && name.starts_with('.') {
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
        let names =
            |hidden| -> Vec<String> { list(&dir, hidden).into_iter().map(|l| l.name).collect() };
        assert_eq!(names(false), ["sub", "a", "b"]);
        assert_eq!(names(true), ["sub", ".secret", "a", "b"]);
        std::fs::remove_dir_all(dir).expect("remove");
    }
}
