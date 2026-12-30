//! Commands shared through a file. It is read only on request, every
//! difference is shown and decided on, and an accepted command behaves like a
//! personal one: it goes into the line panel and is never sent from here.
//!
//! The file may be hostile. Size and number are bounded, and a command with a
//! character that hides, reorders or controls something refuses the file.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::Ui;
use serde::{Deserialize, Serialize};

use crate::file_picker::{Chooser, Want};
use crate::lang::{Texts, fill};
use crate::review::{Field, Item, Kind, Review, Verdict, hidden};
use crate::storage::{Data, Snippet};

/// The largest file.
const MAX_BYTES: u64 = 512 * 1024;
/// The most commands in one file; rejected removals may keep as many more.
const MAX_COMMANDS: usize = 500;
const MAX_NAME: usize = 100;
const MAX_TEXT: usize = 8 * 1024;
const VERSION: u32 = 1;

/// What the vault keeps: where the file is and what was decided.
#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SharedCommands {
    pub path: String,
    pub accepted: Vec<Snippet>,
    pub rejected: Vec<Rejected>,
}

/// A value of the file that was refused; no text: its removal.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rejected {
    pub name: String,
    pub text: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    #[serde(default)]
    command: Vec<Command>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    name: String,
    text: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Unreadable,
    TooLarge,
    /// Not a file of commands.
    Format,
    Newer,
    /// A name or command that is not allowed.
    Invalid,
}

/// The commands of a file by name.
pub type Source = BTreeMap<String, String>;

pub fn parse(bytes: &[u8]) -> Result<Source, Failure> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Failure::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Failure::Format)?;
    // The version first: a newer format may have fields we do not know.
    #[derive(Deserialize)]
    struct Version {
        version: u32,
    }
    let Version { version } = toml::from_str(text).map_err(|_| Failure::Format)?;
    if version > VERSION {
        return Err(Failure::Newer);
    }
    let document: Document = toml::from_str(text).map_err(|_| Failure::Format)?;
    if document.version != VERSION {
        return Err(Failure::Format);
    }
    if document.command.len() > MAX_COMMANDS {
        return Err(Failure::TooLarge);
    }
    let mut source = Source::new();
    for Command { name, text } in document.command {
        // Written on Windows, or ending in the line end of a text block.
        let text = text.replace("\r\n", "\n").trim_end_matches('\n').to_owned();
        let named = !name.is_empty()
            && name.len() <= MAX_NAME
            && name.trim() == name
            && !name.chars().any(hidden);
        let plain = !text.trim().is_empty()
            && text.len() <= MAX_TEXT
            && !text.chars().any(|c| c != '\n' && hidden(c));
        if !named || !plain || source.insert(name, text).is_some() {
            return Err(Failure::Invalid);
        }
    }
    Ok(source)
}

/// Only an ordinary file: reading a pipe or device would not end.
fn read(path: &Path) -> Result<Source, Failure> {
    let metadata = fs::metadata(path).map_err(|_| Failure::Unreadable)?;
    if !metadata.is_file() {
        return Err(Failure::Unreadable);
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| Failure::Unreadable)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Unreadable)?;
    parse(&bytes)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Change {
    pub name: String,
    /// The accepted text; none for a new command.
    pub old: Option<String>,
    /// The text in the file; none for a removal.
    pub new: Option<String>,
}

impl SharedCommands {
    fn get(&self, name: &str) -> Option<&str> {
        let found = self.accepted.iter().find(|c| c.name == name);
        found.map(|c| c.text.as_str())
    }

    /// What differs from the accepted commands and was not refused. Forgets
    /// refusals of values the file no longer has.
    pub fn review(&mut self, source: &Source) -> Vec<Change> {
        let mut rejected = std::mem::take(&mut self.rejected);
        rejected.retain(|r| {
            let now = source.get(&r.name).map(String::as_str);
            now == r.text.as_deref() && self.get(&r.name) != now
        });
        self.rejected = rejected;
        let names: BTreeSet<&str> = source
            .keys()
            .map(String::as_str)
            .chain(self.accepted.iter().map(|c| c.name.as_str()))
            .collect();
        names
            .into_iter()
            .filter(|name| !self.rejected.iter().any(|r| r.name == *name))
            .filter_map(|name| {
                let old = self.get(name);
                let new = source.get(name).map(String::as_str);
                (old != new).then(|| Change {
                    name: name.to_owned(),
                    old: old.map(str::to_owned),
                    new: new.map(str::to_owned),
                })
            })
            .collect()
    }

    pub fn accept(&mut self, change: &Change) {
        self.rejected.retain(|r| r.name != change.name);
        self.accepted.retain(|c| c.name != change.name);
        if let Some(text) = &change.new {
            self.accepted.push(Snippet {
                name: change.name.clone(),
                text: text.clone(),
            });
            self.accepted.sort_by(|a, b| a.name.cmp(&b.name));
        }
    }

    pub fn reject(&mut self, change: &Change) {
        self.rejected.retain(|r| r.name != change.name);
        self.rejected.push(Rejected {
            name: change.name.clone(),
            text: change.new.clone(),
        });
    }
}

/// The changes for the accept screen, in the same order. Another text under a
/// name that is already used is warned about.
fn items(changes: &[Change], texts: &Texts) -> Vec<Item> {
    changes
        .iter()
        .map(|change| {
            let kind = match (&change.old, &change.new) {
                (None, _) => Kind::New,
                (_, None) => Kind::Removed,
                _ => Kind::Changed,
            };
            let warnings = if kind == Kind::Changed {
                vec![texts.shared_commands_changed.to_owned()]
            } else {
                Vec::new()
            };
            Item {
                kind,
                title: change.name.clone(),
                fields: vec![Field {
                    name: texts.shared_commands_text.to_owned(),
                    old: change.old.clone(),
                    new: change.new.clone(),
                }],
                warnings,
                bulk: true,
                after: Vec::new(),
            }
        })
        .collect()
}

#[derive(Default)]
enum Stage {
    #[default]
    Choosing,
    Fetching(Receiver<Result<Source, Failure>>),
    Looking(Vec<Change>, Box<Review>),
    Failed(Failure),
}

/// The part of the commands window that fetches and decides.
#[derive(Default)]
pub struct SharedPanel {
    choose: Chooser,
    path: String,
    loaded: bool,
    stage: Stage,
}

impl SharedPanel {
    /// Whether the file is still being read.
    pub fn fetching(&self) -> bool {
        matches!(self.stage, Stage::Fetching(_))
    }

    /// Returns true when the vault content changed.
    pub fn ui(&mut self, ui: &mut Ui, data: &mut Data, texts: &Texts) -> bool {
        if !self.loaded {
            self.loaded = true;
            self.path.clone_from(&data.shared_commands.path);
        }
        let mut changed = self.receive(data, texts);
        ui.label(texts.shared_commands_explain);
        ui.horizontal(|ui| {
            self.choose.field(
                ui,
                texts.shared_commands_path,
                &mut self.path,
                Want::File,
                texts,
            );
            let ready = !self.fetching() && !self.path.trim().is_empty();
            if ui
                .add_enabled(ready, egui::Button::new(texts.shared_commands_fetch))
                .clicked()
            {
                self.start(ui);
            }
        });
        let mut verdicts = None;
        match &mut self.stage {
            Stage::Choosing => {}
            Stage::Fetching(_) => {
                ui.label(texts.shared_fetching);
            }
            Stage::Failed(failure) => {
                ui.colored_label(ui.visuals().error_fg_color, failed(*failure, texts));
            }
            Stage::Looking(_, review) => verdicts = review.show(ui, texts),
        }
        if let Some(verdicts) = verdicts {
            changed |= self.apply(data, &verdicts, texts);
        }
        changed
    }

    fn start(&mut self, ui: &Ui) {
        let path = PathBuf::from(self.path.trim());
        let (answer, result) = channel();
        let context = ui.ctx().clone();
        let started = std::thread::Builder::new()
            .name("shared-commands".to_owned())
            .spawn(move || {
                // Nobody listens any more when the window was closed.
                let _ = answer.send(read(&path));
                context.request_repaint();
            });
        self.stage = match started {
            Ok(_) => Stage::Fetching(result),
            Err(_) => Stage::Failed(Failure::Unreadable),
        };
    }

    fn receive(&mut self, data: &mut Data, texts: &Texts) -> bool {
        let Stage::Fetching(result) = &self.stage else {
            return false;
        };
        let answer = match result.try_recv() {
            Err(TryRecvError::Empty) => return false,
            // The thread ended without an answer.
            Err(TryRecvError::Disconnected) => Err(Failure::Unreadable),
            Ok(answer) => answer,
        };
        match answer {
            Err(failure) => {
                self.stage = Stage::Failed(failure);
                false
            }
            Ok(source) => {
                let shared = &mut data.shared_commands;
                self.path.trim().clone_into(&mut shared.path);
                let changes = shared.review(&source);
                let review = Review::new(items(&changes, texts), texts);
                self.stage = Stage::Looking(changes, Box::new(review));
                true
            }
        }
    }

    fn apply(&mut self, data: &mut Data, verdicts: &[Verdict], texts: &Texts) -> bool {
        let Stage::Looking(changes, review) = &mut self.stage else {
            return false;
        };
        let shared = &mut data.shared_commands;
        let mut decided = vec![false; changes.len()];
        let (mut accepted, mut rejected) = (0, 0);
        for verdict in verdicts {
            let Some(change) = changes.get(verdict.index) else {
                continue;
            };
            if !verdict.accept {
                shared.reject(change);
                rejected += 1;
            } else if change.old.is_some() || shared.accepted.len() < 2 * MAX_COMMANDS {
                shared.accept(change);
                accepted += 1;
            } else {
                continue;
            }
            decided[verdict.index] = true;
        }
        let mut decided = decided.into_iter();
        changes.retain(|_| !decided.next().unwrap_or_default());
        **review = Review::new(items(changes, texts), texts);
        data.note(fill(
            "shared commands: {} changes accepted, {} rejected",
            &[&accepted.to_string(), &rejected.to_string()],
        ));
        true
    }
}

fn failed(failure: Failure, texts: &Texts) -> &'static str {
    match failure {
        Failure::Unreadable => texts.key_file_unreadable,
        Failure::TooLarge => texts.import_too_large,
        Failure::Format => texts.shared_commands_format,
        Failure::Newer => texts.shared_newer,
        Failure::Invalid => texts.shared_commands_invalid,
    }
}
