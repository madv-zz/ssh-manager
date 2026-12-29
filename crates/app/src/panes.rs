//! Terminals side by side and stacked, and keeping that layout in the vault.
//!
//! A small tree of its own: `egui_tiles` brings its own tab bar and drag
//! behaviour, which would replace the tabs of this program, for more code and
//! dependencies than the two splits needed here.

use std::path::PathBuf;

use egui::{CursorIcon, Pos2, Rect, RichText, Sense, Ui, UiBuilder, Vec2};
use serde::{Deserialize, Serialize};

use crate::cli::{Listed, Target};
use crate::icons::{self, Icon};
use crate::lang::Texts;
use crate::profiles::Shown;
use crate::remote;
use crate::storage::Data;
use crate::window::View;
use crate::workspace::{PRODUCTION, Tab, Workspace, title_of};

/// More would leave no room for a terminal.
pub const MAX_PANES: usize = 6;
/// Tabs restored from a layout; more is a damaged file.
const MAX_SAVED_TABS: usize = 64;
const GAP: f32 = 6.0;

#[derive(Debug, PartialEq)]
enum Node {
    /// A tab by number, or nothing yet.
    Leaf(Option<usize>),
    Split {
        stacked: bool,
        /// The share of the first part.
        ratio: f32,
        parts: Box<[Node; 2]>,
    },
}

impl Node {
    fn leaves<'a>(&'a self, out: &mut Vec<&'a Option<usize>>) {
        match self {
            Self::Leaf(tab) => out.push(tab),
            Self::Split { parts, .. } => parts.iter().for_each(|p| p.leaves(out)),
        }
    }

    fn leaf_mut(&mut self, wanted: &mut usize) -> Option<&mut Node> {
        match self {
            Self::Leaf(_) => {
                if *wanted == 0 {
                    return Some(self);
                }
                *wanted -= 1;
                None
            }
            Self::Split { parts, .. } => {
                let [first, second] = &mut **parts;
                first.leaf_mut(wanted).or_else(|| second.leaf_mut(wanted))
            }
        }
    }

    fn for_each_tab(&mut self, change: &mut impl FnMut(&mut Option<usize>)) {
        match self {
            Self::Leaf(tab) => change(tab),
            Self::Split { parts, .. } => parts.iter_mut().for_each(|p| p.for_each_tab(change)),
        }
    }

    /// Take out the pane at `wanted`; its neighbour gets the room.
    fn remove(&mut self, wanted: &mut usize) -> bool {
        let Self::Split { parts, .. } = self else {
            return false;
        };
        for side in 0..2 {
            if matches!(parts[side], Self::Leaf(_)) {
                if *wanted == 0 {
                    let other = std::mem::replace(&mut parts[1 - side], Self::Leaf(None));
                    *self = other;
                    return true;
                }
                *wanted -= 1;
            } else if parts[side].remove(wanted) {
                return true;
            }
        }
        false
    }

    /// Where each pane goes, and each line between two.
    fn place(
        &mut self,
        area: Rect,
        panes: &mut Vec<(Rect, Option<usize>)>,
        lines: &mut Vec<(Rect, Rect, bool)>,
        ratios: &mut Vec<f32>,
    ) {
        match self {
            Self::Leaf(tab) => panes.push((area, *tab)),
            Self::Split {
                stacked,
                ratio,
                parts,
            } => {
                let (stacked, at) = (*stacked, ratios.len());
                ratios.push(*ratio);
                let size = if stacked { area.height() } else { area.width() };
                let first = (size - GAP).max(0.0) * *ratio;
                let along = |v: f32| {
                    if stacked {
                        Vec2::new(0.0, v)
                    } else {
                        Vec2::new(v, 0.0)
                    }
                };
                let across = if stacked {
                    Vec2::new(area.width(), 0.0)
                } else {
                    Vec2::new(0.0, area.height())
                };
                let cut = area.min + along(first);
                let one = Rect::from_min_max(area.min, cut + across);
                let line = Rect::from_min_max(cut, cut + along(GAP) + across);
                let two = Rect::from_min_max(cut + along(GAP), area.max);
                debug_assert_eq!(at + 1, ratios.len());
                lines.push((line, area, stacked));
                parts[0].place(one, panes, lines, ratios);
                parts[1].place(two, panes, lines, ratios);
            }
        }
    }

    /// The ratios, in the order `place` meets the splits.
    fn set_ratio(&mut self, wanted: &mut usize, value: f32) -> bool {
        let Self::Split { ratio, parts, .. } = self else {
            return false;
        };
        if *wanted == 0 {
            *ratio = value;
            return true;
        }
        *wanted -= 1;
        parts.iter_mut().any(|p| p.set_ratio(wanted, value))
    }
}

pub struct Panes {
    tree: Node,
    focused: usize,
    /// The active tab when the panes were last brought in line with it.
    seen: Option<usize>,
    /// The pane that had the keyboard in the last frame.
    drawn: usize,
    /// A line between panes is being dragged.
    pub(crate) dragging: bool,
}

impl Default for Panes {
    fn default() -> Self {
        Self {
            tree: Node::Leaf(None),
            focused: 0,
            seen: None,
            drawn: 0,
            dragging: false,
        }
    }
}

impl Panes {
    /// The tab of each pane, left to right and top to bottom.
    pub fn shown(&self) -> Vec<Option<usize>> {
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        leaves.into_iter().copied().collect()
    }

    pub fn count(&self) -> usize {
        self.shown().len()
    }

    pub fn focused(&self) -> usize {
        self.focused
    }

    /// The pane with the keyboard shows nothing.
    pub fn focused_empty(&self) -> bool {
        self.count() > 1 && self.shown().get(self.focused) == Some(&None)
    }

    fn set(&mut self, pane: usize, tab: Option<usize>) {
        if let Some(Node::Leaf(leaf)) = self.tree.leaf_mut(&mut { pane }) {
            *leaf = tab;
        }
    }

    /// A tab that became the active one gets the focus, or the focused pane.
    pub(crate) fn sync(&mut self, active: usize, tabs: usize) {
        if tabs == 0 {
            self.tree.for_each_tab(&mut |tab| *tab = None);
            self.seen = None;
            return;
        }
        let shown = self.shown();
        self.focused = self.focused.min(shown.len() - 1);
        if shown.len() == 1 {
            self.set(0, Some(active));
        } else if self.seen != Some(active) {
            match shown.iter().position(|&t| t == Some(active)) {
                Some(pane) => self.focused = pane,
                None => self.set(self.focused, Some(active)),
            }
        }
        self.seen = Some(active);
    }

    /// Give a pane the keyboard; returns the tab it shows.
    fn focus(&mut self, pane: usize, active: &mut usize) {
        self.focused = pane;
        if let Some(Some(tab)) = self.shown().get(pane) {
            *active = *tab;
        }
        self.seen = Some(*active);
    }

    /// Split the focused pane. The new one shows the next tab not yet visible.
    pub fn split(&mut self, stacked: bool, active: &mut usize, tabs: usize) {
        let shown = self.shown();
        if tabs == 0 || shown.len() >= MAX_PANES {
            return;
        }
        let next = (0..tabs).find(|&t| !shown.contains(&Some(t)));
        let focused = self.focused;
        let Some(node) = self.tree.leaf_mut(&mut { focused }) else {
            return;
        };
        let old = std::mem::replace(node, Node::Leaf(None));
        *node = Node::Split {
            stacked,
            ratio: 0.5,
            parts: Box::new([old, Node::Leaf(next)]),
        };
        self.focus(focused + 1, active);
    }

    /// Stop showing the focused pane; the tab stays open.
    pub fn close_pane(&mut self, active: &mut usize) {
        if self.count() < 2 {
            return;
        }
        self.tree.remove(&mut { self.focused });
        let pane = self.focused.saturating_sub(1);
        self.focus(pane, active);
    }

    /// Tab `index` is gone; `active` was already renumbered.
    pub(crate) fn closed(&mut self, index: usize, active: &mut usize) {
        let shown = self.shown();
        let pane = shown.iter().position(|&t| t == Some(index));
        if let Some(pane) = pane
            && shown.len() > 1
        {
            self.tree.remove(&mut { pane });
            if pane < self.focused || self.focused >= shown.len() - 1 {
                self.focused = self.focused.saturating_sub(1);
            }
        }
        self.tree.for_each_tab(&mut |tab| {
            *tab = match *tab {
                Some(t) if t == index => None,
                Some(t) if t > index => Some(t - 1),
                other => other,
            };
        });
        let focused = self.focused;
        if pane.is_some() {
            self.focus(focused, active);
        }
        self.seen = Some(*active);
    }
}

/// One open tab as the vault keeps it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTab {
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub key: Option<String>,
    pub tag: String,
    /// The host came from a list, with its jump host and old algorithms.
    pub listed: bool,
    pub jump: Option<String>,
    pub allow_old: Vec<String>,
    /// The name and tag the host was picked with, for the profiles.
    pub name: String,
    pub source_tag: String,
}

/// A node of the tree, written parent first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedPane {
    /// 0: a terminal, 1: side by side, 2: stacked.
    pub split: u8,
    pub ratio: f32,
    pub tab: Option<usize>,
}

/// The tabs and panes of the last time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedLayout {
    pub active: usize,
    pub panes: Vec<SavedPane>,
    pub tabs: Vec<SavedTab>,
}

fn save_node(node: &Node, numbers: &[Option<usize>], out: &mut Vec<SavedPane>) {
    match node {
        Node::Leaf(tab) => out.push(SavedPane {
            tab: tab.and_then(|t| numbers.get(t).copied().flatten()),
            ..SavedPane::default()
        }),
        Node::Split {
            stacked,
            ratio,
            parts,
        } => {
            out.push(SavedPane {
                split: if *stacked { 2 } else { 1 },
                ratio: *ratio,
                tab: None,
            });
            parts.iter().for_each(|p| save_node(p, numbers, out));
        }
    }
}

/// `None` when what was stored is not a tree this program can show.
fn load_node(
    saved: &mut impl Iterator<Item = SavedPane>,
    tabs: usize,
    leaves: &mut usize,
    depth: usize,
) -> Option<Node> {
    let node = saved.next()?;
    if node.split == 0 {
        *leaves += 1;
        return (*leaves <= MAX_PANES).then(|| Node::Leaf(node.tab.filter(|&t| t < tabs)));
    }
    if depth >= MAX_PANES || node.split > 2 {
        return None;
    }
    let first = load_node(saved, tabs, leaves, depth + 1)?;
    let second = load_node(saved, tabs, leaves, depth + 1)?;
    let ratio = if node.ratio.is_finite() {
        node.ratio.clamp(0.1, 0.9)
    } else {
        0.5
    };
    Some(Node::Split {
        stacked: node.split == 2,
        ratio,
        parts: Box::new([first, second]),
    })
}

impl Workspace {
    /// The tabs and panes as they are now.
    pub(crate) fn layout(&self) -> SavedLayout {
        let mut tabs = Vec::new();
        let numbers: Vec<Option<usize>> = self
            .tabs
            .iter()
            .map(|tab| {
                let target = tab.target.as_ref()?;
                if tabs.len() >= MAX_SAVED_TABS {
                    return None;
                }
                tabs.push(SavedTab {
                    host: target.host.clone(),
                    user: target.user.clone(),
                    port: target.port,
                    key: target
                        .key
                        .as_ref()
                        .and_then(|k| k.to_str())
                        .map(str::to_owned),
                    tag: tab.view.saved.tag.clone(),
                    name: tab.view.saved.shown.name.clone(),
                    source_tag: tab.view.saved.shown.tag.clone(),
                    listed: target.listed.is_some(),
                    jump: target.listed.as_ref().and_then(|l| l.jump.clone()),
                    allow_old: target
                        .listed
                        .as_ref()
                        .map(|l| l.allow_old.clone())
                        .unwrap_or_default(),
                });
                Some(tabs.len() - 1)
            })
            .collect();
        if tabs.is_empty() {
            return SavedLayout::default();
        }
        let mut panes = Vec::new();
        save_node(&self.panes.tree, &numbers, &mut panes);
        SavedLayout {
            active: numbers.get(self.active).copied().flatten().unwrap_or(0),
            panes,
            tabs,
        }
    }

    /// Put the tabs of the last time back, without connecting any of them.
    pub(crate) fn restore_layout(&mut self) {
        let Some(storage) = &self.storage else {
            return;
        };
        let saved = storage.data.layout.clone();
        if saved.tabs.is_empty() || saved.tabs.len() > MAX_SAVED_TABS {
            return;
        }
        // Tabs from the command line come after them.
        let later = std::mem::take(&mut self.tabs);
        for tab in saved.tabs {
            let target = Target {
                host: tab.host,
                user: tab.user,
                port: tab.port,
                key: tab.key.map(PathBuf::from),
                listed: tab.listed.then_some(Listed {
                    jump: tab.jump,
                    allow_old: tab.allow_old,
                }),
            };
            let mut view = View {
                screen: remote::host_of(&target.host).is_some(),
                ..View::default()
            };
            let tag = self.sidebar.tag_for(&target, &tab.tag);
            #[cfg(feature = "rdp")]
            {
                view.desktop = crate::desktop::Desktop::of(&target, &tag).map(Box::new);
            }
            let shown = Shown {
                name: tab.name,
                tag: tab.source_tag,
            };
            view.lines.vendor = self.vendor_for(&target, &shown, &tag);
            view.saved.shown = shown;
            view.highlighter = Some(highlight::Highlighter::new(view.lines.vendor));
            view.saved.dormant = true;
            // The tag of the list counts too: it may have changed since.
            let production = crate::sidebar::is_production(&tag)
                || self
                    .sidebar
                    .hosts
                    .iter()
                    .any(|h| h.name == target.host && h.is_production());
            view.saved.tag = tag;
            self.tabs.push(Tab {
                title: title_of(&target),
                target: Some(target),
                production,
                view,
            });
        }
        let restored = self.tabs.len();
        self.tabs.extend(later);
        self.active = saved.active.min(restored - 1);
        let mut nodes = saved.panes.into_iter();
        if let Some(tree) = load_node(&mut nodes, restored, &mut 0, 0) {
            self.panes.tree = tree;
        }
        let pane = self
            .panes
            .shown()
            .iter()
            .position(|&t| t == Some(self.active));
        self.panes.focused = pane.unwrap_or(0);
        self.panes.seen = Some(self.active);
        if self.tabs.len() > restored {
            self.active = self.tabs.len() - 1;
        }
    }

    /// Draw the panes where the one terminal was.
    pub(crate) fn show_panes(&mut self, ui: &mut Ui) {
        let single = self.panes.count() == 1;
        let texts = self.prefs.texts();
        let area = ui.available_rect_before_wrap();
        let (mut panes, mut lines, mut ratios) = (Vec::new(), Vec::new(), Vec::new());
        self.panes
            .tree
            .place(area, &mut panes, &mut lines, &mut ratios);
        if !single {
            let pressed = ui.input(|i| i.pointer.any_pressed());
            let hit = panes.iter().position(|(r, _)| ui.rect_contains_pointer(*r));
            if pressed && let Some(pane) = hit {
                let mut active = self.active;
                self.panes.focus(pane, &mut active);
                self.active = active;
            }
        }
        // The terminal that had the keyboard gives it up.
        if self.panes.drawn != self.panes.focused {
            self.panes.drawn = self.panes.focused;
            ui.memory_mut(egui::Memory::stop_text_input);
        }
        if single {
            let tab = &mut self.tabs[self.active];
            tab.view.pane = 0;
            tab.view.focused = true;
            let data = self.storage.as_ref().map(|s| &s.data);
            tab.view.show(ui, data);
        } else {
            for (number, (rect, tab)) in panes.iter().enumerate() {
                let focused = number == self.panes.focused;
                let tab = tab.and_then(|t| self.tabs.get_mut(t));
                let builder = UiBuilder::new().id_salt(("pane", number)).max_rect(*rect);
                ui.scope_builder(builder, |ui| {
                    ui.set_clip_rect(rect.intersect(ui.clip_rect()));
                    let data = self.storage.as_ref().map(|s| &s.data);
                    pane(ui, number, focused, tab, data, texts);
                });
            }
            self.drag_lines(ui, &lines);
            ui.advance_cursor_after_rect(area);
        }
        if let Some(index) = self.tabs.iter().position(|t| t.view.saved.asked) {
            self.tabs[index].view.saved.asked = false;
            self.connect_dormant(index);
            ui.ctx().request_repaint();
        }
    }

    fn drag_lines(&mut self, ui: &Ui, lines: &[(Rect, Rect, bool)]) {
        self.panes.dragging = false;
        for (number, &(line, whole, stacked)) in lines.iter().enumerate() {
            let id = ui.id().with(("pane line", number));
            let response = ui.interact(line, id, Sense::drag());
            let cursor = if stacked {
                CursorIcon::ResizeVertical
            } else {
                CursorIcon::ResizeHorizontal
            };
            let response = response.on_hover_cursor(cursor);
            if response.dragged()
                && let Some(Pos2 { x, y }) = response.interact_pointer_pos()
            {
                self.panes.dragging = true;
                let ratio = if stacked {
                    (y - whole.top()) / whole.height().max(1.0)
                } else {
                    (x - whole.left()) / whole.width().max(1.0)
                };
                let ratio = ratio.clamp(0.1, 0.9);
                self.panes.tree.set_ratio(&mut { number }, ratio);
                ui.ctx().request_repaint();
            }
            let colour = ui.visuals().widgets.noninteractive.bg_stroke.color;
            ui.painter().rect_filled(line.shrink(1.0), 0.0, colour);
        }
    }

    /// Start a restored tab; only ever after a click.
    pub fn connect_dormant(&mut self, index: usize) {
        if self.gate.is_some() || !self.tabs.get(index).is_some_and(|t| t.view.saved.dormant) {
            return;
        }
        // A Remote Desktop tab connects from its own login screen.
        if self.tabs[index].view.is_desktop() {
            let tab = &mut self.tabs[index];
            tab.view.saved.dormant = false;
            if let (Some(storage), Some(target)) = (&mut self.storage, &tab.target) {
                let user = target.user.as_deref().unwrap_or_default();
                storage
                    .data
                    .note(format!("session opened: {user}@{}", target.host));
                self.dirty = true;
            }
            return;
        }
        let extras = self.extras_for(index);
        let tab = &mut self.tabs[index];
        let Some(target) = tab.target.clone() else {
            return;
        };
        tab.view.saved.dormant = false;
        tab.view.session = Some((self.connect)(&target, extras));
        let tag = tab.view.saved.tag.clone();
        if let Some(storage) = &mut self.storage {
            let user = target.user.as_deref().unwrap_or_default();
            storage
                .data
                .note(format!("session opened: {user}@{}", target.host));
            match crate::logging::SessionLog::start(storage, &target.host, &tag) {
                Some(Ok(log)) => tab.view.log = Some(log),
                Some(Err(error)) => tab.view.status = error,
                None => {}
            }
            self.dirty = true;
        }
    }

    /// The production hosts on the screen. All of them, so that the line above
    /// the panes does not come and go, and move them, when the focus moves.
    pub(crate) fn production_shown(&self) -> String {
        let mut shown = self.panes.shown();
        if shown.len() == 1 {
            shown = vec![Some(self.active)];
        }
        let names: Vec<&str> = shown
            .into_iter()
            .filter_map(|tab| self.tabs.get(tab?))
            .filter(|tab| tab.production)
            .map(|tab| tab.title.as_str())
            .collect();
        names.join(", ")
    }

    /// The buttons beside the tabs.
    pub(crate) fn pane_buttons(&mut self, ui: &mut Ui) {
        let texts = self.prefs.texts();
        let count = self.panes.count();
        let mut active = self.active;
        ui.add_enabled_ui(count < MAX_PANES, |ui| {
            if icons::button(ui, Icon::SplitRight, texts.split_right, false).clicked() {
                self.panes.split(false, &mut active, self.tabs.len());
            }
            if icons::button(ui, Icon::SplitDown, texts.split_down, false).clicked() {
                self.panes.split(true, &mut active, self.tabs.len());
            }
        });
        if count > 1 && icons::button(ui, Icon::ClosePane, texts.close_pane, false).clicked() {
            self.panes.close_pane(&mut active);
        }
        if count != self.panes.count() {
            ui.ctx().request_repaint();
        }
        self.active = active;
    }
}

/// One of several panes: its name, then the terminal.
fn pane(
    ui: &mut Ui,
    number: usize,
    focused: bool,
    tab: Option<&mut Tab>,
    data: Option<&Data>,
    texts: &Texts,
) {
    let Some(tab) = tab else {
        ui.label(texts.empty_pane);
        return;
    };
    let files = tab.view.files.as_ref().is_some_and(|f| f.asking());
    let mark = if tab.view.question.is_some() || tab.view.screen_asking() || files {
        "? "
    } else {
        ""
    };
    let pointer = if focused { "> " } else { "" };
    let mut title = RichText::new(format!("{pointer}{mark}[{}]", tab.title));
    if tab.production {
        title = title
            .color(egui::Color32::WHITE)
            .background_color(PRODUCTION);
    }
    ui.add(egui::Label::new(title).truncate());
    tab.view.pane = number;
    tab.view.focused = focused;
    tab.view.show(ui, data);
}
