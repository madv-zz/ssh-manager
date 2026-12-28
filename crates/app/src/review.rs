//! Looking at changes from somewhere else and deciding on each: accept, reject
//! or later. Later is the default, so nothing is taken over without a choice.
//!
//! The view knows nothing about where the changes come from: the caller makes
//! one [`Item`] per change and gets back a [`Verdict`] per decided item. It
//! runs and stores nothing itself.
//!
//! Every text of an item may be hostile. It is shown completely, as text:
//! characters that hide or reorder what is on screen are written out, and long
//! values continue on the next line instead of being cut off.

use std::collections::BTreeSet;

use egui::{Label, RichText, ScrollArea, Ui};
pub use sync::Kind;
use sync::{Change, Host, Warning};

use crate::lang::{Texts, fill};
use crate::netbox_source;
use crate::profiles::{self, HostProfile};
use crate::resolve;

/// Characters on one line; longer values go on below.
const LINE: usize = 72;

/// One value of a changed thing. `old` is what is accepted now, `new` what it
/// would become.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Field {
    pub name: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// One change to decide on.
#[derive(Clone, Debug)]
pub struct Item {
    pub kind: Kind,
    pub title: String,
    pub fields: Vec<Field>,
    /// Why it needs a closer look. A warned item is never accepted in bulk.
    pub warnings: Vec<String>,
    /// Whether "accept all" may take it, if it has no warnings.
    pub bulk: bool,
    /// Items that must be decided before, or together with, accepting this one.
    pub after: Vec<usize>,
}

/// What the user decided about the item with this index.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Verdict {
    pub index: usize,
    pub accept: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Row {
    /// The buttons and the first line of the title.
    Head(usize),
    /// A line of an item, by index into its lines.
    Line(usize, usize),
}

struct Line {
    text: String,
    warning: bool,
}

struct Entry {
    item: Item,
    title: String,
    lines: Vec<Line>,
    /// `None`: later.
    choice: Option<bool>,
}

/// The changes and what is chosen so far.
pub struct Review {
    entries: Vec<Entry>,
    rows: Vec<Row>,
}

impl Review {
    pub fn new(items: Vec<Item>, texts: &Texts) -> Self {
        let mut rows = Vec::new();
        let entries: Vec<Entry> = items
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                let kind = match item.kind {
                    Kind::New => texts.review_new,
                    Kind::Changed => texts.review_changed,
                    Kind::Removed => texts.review_removed,
                };
                let mut title = lines_of(&fill(kind, &[&item.title]));
                let head = title.remove(0);
                let mut lines: Vec<Line> = title.into_iter().map(plain).collect();
                for warning in &item.warnings {
                    let text = fill(texts.review_warning, &[warning]);
                    lines.extend(lines_of(&text).into_iter().map(|text| Line {
                        text,
                        warning: true,
                    }));
                }
                for field in &item.fields {
                    for text in described(field, item.kind, texts) {
                        lines.extend(lines_of(&text).into_iter().map(plain));
                    }
                }
                rows.push(Row::Head(index));
                rows.extend((0..lines.len()).map(|line| Row::Line(index, line)));
                Entry {
                    item,
                    title: head,
                    lines,
                    choice: None,
                }
            })
            .collect();
        Self { entries, rows }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The decided items; the others are for later.
    fn verdicts(&self) -> Vec<Verdict> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| entry.choice.map(|accept| Verdict { index, accept }))
            .collect()
    }

    /// Whether an accepted item still waits for a decision on another.
    fn waits(&self, index: usize) -> bool {
        let entry = &self.entries[index];
        entry.choice == Some(true)
            && entry.item.after.iter().any(|&other| {
                self.entries
                    .get(other)
                    .is_some_and(|other| other.choice.is_none())
            })
    }

    fn bulk(&self) -> impl Iterator<Item = usize> {
        self.entries.iter().enumerate().filter_map(|(index, e)| {
            (e.choice.is_none() && e.item.bulk && e.item.warnings.is_empty()).then_some(index)
        })
    }

    /// Draw the changes. Returns the decisions when the user applies them.
    pub fn show(&mut self, ui: &mut Ui, texts: &Texts) -> Option<Vec<Verdict>> {
        if self.entries.is_empty() {
            ui.label(texts.review_nothing);
            return None;
        }
        let waiting = (0..self.entries.len()).any(|index| self.waits(index));
        let verdicts = self.verdicts();
        let bulk: Vec<usize> = self.bulk().collect();
        let mut apply = false;
        ui.horizontal(|ui| {
            let label = fill(texts.review_accept_all, &[&bulk.len().to_string()]);
            if ui
                .add_enabled(!bulk.is_empty(), egui::Button::new(label))
                .clicked()
            {
                for &index in &bulk {
                    self.entries[index].choice = Some(true);
                }
            }
            let accepted = verdicts.iter().filter(|v| v.accept).count();
            let label = fill(
                texts.review_apply,
                &[
                    &accepted.to_string(),
                    &(verdicts.len() - accepted).to_string(),
                ],
            );
            let ready = !verdicts.is_empty() && !waiting;
            apply = ui.add_enabled(ready, egui::Button::new(label)).clicked();
        });
        if waiting {
            ui.colored_label(ui.visuals().warn_fg_color, texts.review_wait);
        }
        ui.separator();
        let height = ui.spacing().interact_size.y;
        // Only the visible lines are built, so a long list costs little.
        ScrollArea::both()
            .max_height(360.0)
            .auto_shrink([false, true])
            .show_rows(ui, height, self.rows.len(), |ui, visible| {
                for row in visible {
                    let row = self.rows[row];
                    ui.horizontal(|ui| self.row(ui, row, texts));
                }
            });
        apply.then_some(verdicts)
    }

    fn row(&mut self, ui: &mut Ui, row: Row, texts: &Texts) {
        match row {
            Row::Head(index) => {
                let waits = self.waits(index);
                let entry = &mut self.entries[index];
                for (accept, label) in [(true, texts.review_accept), (false, texts.review_reject)] {
                    let chosen = entry.choice == Some(accept);
                    if ui.selectable_label(chosen, label).clicked() {
                        entry.choice = (!chosen).then_some(accept);
                    }
                }
                let mut title = RichText::new(&entry.title).strong();
                if waits {
                    title = title.color(ui.visuals().warn_fg_color);
                }
                ui.add(Label::new(title).extend());
            }
            Row::Line(index, line) => {
                let line = &self.entries[index].lines[line];
                let mut text = RichText::new(&line.text);
                if line.warning {
                    text = text.color(ui.visuals().warn_fg_color);
                }
                ui.add(Label::new(text).extend());
            }
        }
    }
}

fn plain(text: String) -> Line {
    Line {
        text,
        warning: false,
    }
}

/// The field as one or two texts.
fn described(field: &Field, kind: Kind, texts: &Texts) -> Vec<String> {
    let name = field.name.as_str();
    let one = |value: &str| format!("    {name}: {value}");
    let none = texts.review_none;
    match (kind, &field.old, &field.new) {
        (Kind::Changed, old, new) if old != new => {
            let old = old.as_deref().unwrap_or(none);
            let new = new.as_deref().unwrap_or(none);
            vec![
                fill(texts.review_old, &[name, old]),
                fill(texts.review_to, &[name, new]),
            ]
        }
        (_, _, Some(value)) | (_, Some(value), None) => vec![one(value)],
        (_, None, None) => Vec::new(),
    }
}

/// Whether a character hides, reorders or imitates something on screen.
pub(crate) fn hidden(c: char) -> bool {
    c.is_control()
        || (c.is_whitespace() && c != ' ')
        || matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}'
            | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e0fff}')
}

/// The text as lines that fit: its own line ends kept, everything else that
/// could mislead written out. At least one line.
fn lines_of(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for part in text.split('\n') {
        let mut line = String::new();
        let mut length = 0;
        for c in part.chars() {
            let piece = if hidden(c) {
                c.escape_unicode().to_string()
            } else {
                c.to_string()
            };
            if length + piece.len().max(1) > LINE && length > 0 {
                lines.push(std::mem::replace(&mut line, "        ".to_owned()));
                length = 8;
            }
            length += if hidden(c) { piece.len() } else { 1 };
            line.push_str(&piece);
        }
        lines.push(line);
    }
    lines
}

/// Changes of a shared host list, in the same order, so that a [`Verdict`]
/// names the change with the same index.
pub fn host_items(changes: &[Change], texts: &Texts) -> Vec<Item> {
    changes
        .iter()
        .enumerate()
        .map(|(index, change)| {
            let host = change.new.as_ref().or(change.old.as_ref());
            let old = change.old.as_ref().map(values);
            let new = change.new.as_ref().map(values);
            let fields = names(texts)
                .into_iter()
                .enumerate()
                .filter_map(|(at, name)| {
                    let value = |side: &Option<Vec<Option<String>>>| {
                        side.as_ref().and_then(|values| values[at].clone())
                    };
                    let field = Field {
                        name: name.to_owned(),
                        old: value(&old),
                        new: value(&new),
                    };
                    (field.old.is_some() || field.new.is_some()).then_some(field)
                })
                .collect();
            let after = compared_by(changes, index);
            Item {
                kind: change.kind(),
                title: host.map_or_else(String::new, |h| format!("{} ({})", h.name, h.id)),
                fields,
                warnings: change.warnings.iter().map(|w| warned(w, texts)).collect(),
                bulk: after.is_empty(),
                after,
            }
        })
        .collect()
}

/// Say of every new or changed host of a shared list which user and key a
/// profile of the user would give it, and give each of its jump hosts. The list
/// chooses the names, addresses and tags that profiles go by, so such a change is
/// never accepted in bulk. `items` are those of [`host_items`] for the same
/// changes.
pub fn warn_profiles(
    items: &mut [Item],
    changes: &[Change],
    profiles: &[HostProfile],
    texts: &Texts,
) {
    for (item, change) in items.iter_mut().zip(changes) {
        let Some(host) = &change.new else {
            continue;
        };
        let (entry, _) = netbox_source::entry(host);
        let known = [entry.name.as_str(), entry.address.as_str()];
        for (name, user, key) in profiles::choosing(profiles, &known, &entry.tag) {
            // The user the list names goes before that of a profile.
            let user = user.filter(|_| host.user.is_none());
            if let Some(given) = given(user, key, texts) {
                let text = fill(texts.review_profile, &[name, &given]);
                item.warnings.push(text);
            }
        }
        // A jump host has only its address: no name or tag of the list.
        let jumps = host.jump.iter().flat_map(|jumps| jumps.split(','));
        for jump in jumps.filter_map(resolve::jump_target) {
            for (name, user, key) in profiles::choosing(profiles, &[&jump.host], "") {
                let user = user.filter(|_| jump.user.is_none());
                if let Some(given) = given(user, key, texts) {
                    let values = [name, &jump.host, &given];
                    let text = fill(texts.review_profile_jump, &values);
                    item.warnings.push(text);
                }
            }
        }
    }
}

/// What a profile gives, as text; `None` when it gives nothing.
fn given(user: Option<&str>, key: Option<&str>, texts: &Texts) -> Option<String> {
    let given: Vec<String> = [
        user.map(|user| fill(texts.review_profile_user, &[user])),
        key.map(|key| fill(texts.review_profile_key, &[key])),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!given.is_empty()).then(|| given.join(", "))
}

/// The warned changes that are compared with what this change takes away, by
/// removing or renaming it. Accepting it first would drop their warning.
fn compared_by(changes: &[Change], index: usize) -> Vec<usize> {
    let change = &changes[index];
    let Some(old) = &change.old else {
        return Vec::new();
    };
    let name = old.name.to_lowercase();
    if change
        .new
        .as_ref()
        .is_some_and(|new| new.name.to_lowercase() == name)
    {
        return Vec::new();
    }
    let found: BTreeSet<usize> = changes
        .iter()
        .enumerate()
        .filter(|(other, c)| *other != index && !c.warnings.is_empty())
        .filter(|(_, c)| {
            c.new
                .as_ref()
                .is_some_and(|n| n.name.to_lowercase() == name)
        })
        .map(|(other, _)| other)
        .collect();
    found.into_iter().collect()
}

fn warned(warning: &Warning, texts: &Texts) -> String {
    match warning {
        Warning::Address => texts.review_warn_address.to_owned(),
        Warning::Jump => texts.review_warn_jump.to_owned(),
        Warning::Weaker(algorithms) => fill(texts.review_warn_weaker, &[&algorithms.join(", ")]),
    }
}

/// The names of the values of a host, in the order of [`values`].
fn names(texts: &Texts) -> [&'static str; 13] {
    [
        texts.review_name,
        texts.review_address,
        texts.review_port,
        texts.review_user,
        texts.review_jump,
        texts.review_allow_old,
        texts.review_folder,
        texts.review_site,
        texts.review_region,
        texts.review_role,
        texts.review_tags,
        texts.review_site_group,
        texts.review_manufacturer,
    ]
}

/// Every value of a host but its id. Spelled out without `..`, so that a new
/// field cannot be left unseen.
fn values(host: &Host) -> Vec<Option<String>> {
    let Host {
        id: _,
        name,
        address,
        port,
        user,
        jump,
        allow_old,
        folder,
        site,
        region,
        role,
        tags,
        site_group,
        manufacturer,
    } = host;
    let list = |list: &[String]| (!list.is_empty()).then(|| list.join(", "));
    vec![
        Some(name.clone()),
        Some(address.clone()),
        Some(port.to_string()),
        user.clone(),
        jump.clone(),
        list(allow_old),
        folder.clone(),
        site.clone(),
        region.clone(),
        role.clone(),
        list(tags),
        site_group.clone(),
        manufacturer.clone(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_and_hidden_text_is_all_there() {
        let text = format!("a\u{202e}b\tc\nd{}", "x".repeat(200));
        let lines = lines_of(&text);
        assert_eq!(lines[0], "a\\u{202e}b\\u{9}c");
        assert!(lines.iter().all(|l| l.chars().count() <= LINE), "{lines:?}");
        let joined: String = lines[1..].iter().map(|l| l.trim_start()).collect();
        assert_eq!(joined, format!("d{}", "x".repeat(200)));
    }
}
