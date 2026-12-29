//! Terminals side by side and stacked, and keeping that layout in the vault.
//!
//! A small tree of its own: `egui_tiles` brings its own tab bar and drag
//! behaviour, which would replace the tabs of this program, for more code and
//! dependencies than the two splits needed here.

use std::collections::HashSet;
use std::path::PathBuf;

use egui::{CursorIcon, Pos2, Rect, Sense, Ui, UiBuilder, Vec2};
use serde::{Deserialize, Serialize};

use crate::cli::{Listed, Target};
use crate::icons::{self, Icon};
use crate::lang::{Texts, fill};
use crate::profiles::Shown;
use crate::remote;
use crate::storage::Data;
use crate::window::View;
use crate::workspace::{DraggedTab, Tab, TabAction, Workspace, tab_row, title_of};

/// More would leave no room for a terminal.
pub const MAX_PANES: usize = 6;
/// Tabs restored from a layout; more is a damaged file.
const MAX_SAVED_TABS: usize = 64;
const GAP: f32 = 6.0;

/// The tabs of one pane, by number, and the one it shows. With one pane it
/// holds every tab.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Leaf {
    /// In the order of the tabs.
    tabs: Vec<usize>,
    shown: Option<usize>,
}

impl Leaf {
    fn of(tab: Option<usize>) -> Self {
        Self {
            tabs: tab.into_iter().collect(),
            shown: tab,
        }
    }

    fn add(&mut self, tab: usize) {
        if let Err(at) = self.tabs.binary_search(&tab) {
            self.tabs.insert(at, tab);
        }
    }

    /// Take a tab out; the one after it, or before it, comes in front.
    fn take(&mut self, tab: usize) {
        let Some(at) = self.tabs.iter().position(|&t| t == tab) else {
            return;
        };
        self.tabs.remove(at);
        if self.shown == Some(tab) {
            self.shown = self.tabs.get(at).or(self.tabs.last()).copied();
        }
    }
}

#[derive(Debug, PartialEq)]
enum Node {
    Leaf(Leaf),
    Split {
        stacked: bool,
        /// The share of the first part.
        ratio: f32,
        parts: Box<[Node; 2]>,
    },
}

impl Node {
    fn leaves<'a>(&'a self, out: &mut Vec<&'a Leaf>) {
        match self {
            Self::Leaf(leaf) => out.push(leaf),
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

    fn for_each_leaf(&mut self, change: &mut impl FnMut(&mut Leaf)) {
        match self {
            Self::Leaf(leaf) => change(leaf),
            Self::Split { parts, .. } => parts.iter_mut().for_each(|p| p.for_each_leaf(change)),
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
                    let other =
                        std::mem::replace(&mut parts[1 - side], Self::Leaf(Leaf::default()));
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
            Self::Leaf(leaf) => panes.push((area, leaf.shown)),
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
    pub(crate) seen: Option<usize>,
    /// How high the tab row of each pane was in the last frame.
    rows: Vec<f32>,
    /// The pane that had the keyboard in the last frame.
    drawn: usize,
    /// A line between panes is being dragged.
    pub(crate) dragging: bool,
    /// What was clicked in the tab row of a pane, for after it is drawn.
    pub(crate) action: Option<TabAction>,
}

impl Default for Panes {
    fn default() -> Self {
        Self {
            tree: Node::Leaf(Leaf::default()),
            focused: 0,
            seen: None,
            rows: Vec::new(),
            drawn: 0,
            dragging: false,
            action: None,
        }
    }
}

impl Panes {
    fn leaves(&self) -> Vec<&Leaf> {
        let mut leaves = Vec::new();
        self.tree.leaves(&mut leaves);
        leaves
    }

    /// The tab each pane shows, left to right and top to bottom.
    pub fn shown(&self) -> Vec<Option<usize>> {
        self.leaves().into_iter().map(|leaf| leaf.shown).collect()
    }

    /// The tabs of each pane, in the same order.
    pub fn groups(&self) -> Vec<Vec<usize>> {
        self.leaves()
            .into_iter()
            .map(|leaf| leaf.tabs.clone())
            .collect()
    }

    pub fn count(&self) -> usize {
        self.leaves().len()
    }

    pub fn focused(&self) -> usize {
        self.focused
    }

    /// The pane with the keyboard shows nothing.
    pub fn focused_empty(&self) -> bool {
        self.count() > 1 && self.shown().get(self.focused) == Some(&None)
    }

    fn leaf(&mut self, pane: usize) -> Option<&mut Leaf> {
        match self.tree.leaf_mut(&mut { pane }) {
            Some(Node::Leaf(leaf)) => Some(leaf),
            _ => None,
        }
    }

    /// The pane a tab belongs to.
    fn owner(&self, tab: usize) -> Option<usize> {
        self.leaves()
            .iter()
            .position(|leaf| leaf.tabs.contains(&tab))
    }

    /// Tabs that belong to no pane yet go to the focused one.
    fn adopt(&mut self, tabs: usize) {
        self.focused = self.focused.min(self.count() - 1);
        let lost: Vec<usize> = (0..tabs).filter(|&t| self.owner(t).is_none()).collect();
        if let Some(leaf) = self.leaf(self.focused) {
            for tab in lost {
                leaf.add(tab);
            }
        }
        self.tree.for_each_leaf(&mut |leaf| {
            leaf.shown = leaf.shown.or_else(|| leaf.tabs.first().copied());
        });
    }

    /// A tab that became the active one comes in front in its pane, which
    /// gets the focus. A new tab belongs to the focused pane.
    pub(crate) fn sync(&mut self, active: usize, tabs: usize) {
        if tabs == 0 {
            self.tree.for_each_leaf(&mut |leaf| *leaf = Leaf::default());
            self.seen = None;
            return;
        }
        self.adopt(tabs);
        let single = self.count() == 1;
        if (single || self.seen != Some(active))
            && let Some(pane) = self.owner(active)
        {
            self.focused = pane;
            if let Some(leaf) = self.leaf(pane) {
                leaf.shown = Some(active);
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

    /// Split the focused pane. The new one takes over a tab that was not
    /// visible, of this pane if it has one.
    pub fn split(&mut self, stacked: bool, active: &mut usize, tabs: usize) {
        if tabs == 0 || self.count() >= MAX_PANES {
            return;
        }
        self.adopt(tabs);
        let shown = self.shown();
        let hidden = |t: &usize| !shown.contains(&Some(*t));
        let focused = self.focused;
        let next = self.leaves()[focused]
            .tabs
            .iter()
            .copied()
            .find(hidden)
            .or_else(|| (0..tabs).find(hidden));
        if let Some(next) = next {
            self.tree.for_each_leaf(&mut |leaf| leaf.take(next));
        }
        let Some(node) = self.tree.leaf_mut(&mut { focused }) else {
            return;
        };
        let old = std::mem::replace(node, Node::Leaf(Leaf::default()));
        *node = Node::Split {
            stacked,
            ratio: 0.5,
            parts: Box::new([old, Node::Leaf(Leaf::of(next))]),
        };
        self.focus(focused + 1, active);
    }

    /// Stop showing the focused pane; its tabs stay open, in its neighbour.
    pub fn close_pane(&mut self, active: &mut usize) {
        if self.count() < 2 {
            return;
        }
        let tabs = self.leaves()[self.focused].tabs.clone();
        self.tree.remove(&mut { self.focused });
        let pane = self.focused.saturating_sub(1);
        if let Some(leaf) = self.leaf(pane) {
            for tab in tabs {
                leaf.add(tab);
            }
            leaf.shown = leaf.shown.or_else(|| leaf.tabs.first().copied());
        }
        self.focus(pane, active);
    }

    /// Put a tab in another pane; a pane left without tabs goes.
    pub fn move_tab(&mut self, tab: usize, to: usize, active: &mut usize) {
        let Some(from) = self.owner(tab) else {
            return;
        };
        if from == to || to >= self.count() {
            return;
        }
        if let Some(leaf) = self.leaf(to) {
            leaf.add(tab);
            leaf.shown = Some(tab);
        }
        let mut to = to;
        let mut empty = false;
        if let Some(leaf) = self.leaf(from) {
            leaf.take(tab);
            empty = leaf.tabs.is_empty();
        }
        if empty {
            self.tree.remove(&mut { from });
            to -= usize::from(from < to);
        }
        self.focus(to, active);
    }

    /// Tab `index` is gone; `active` was already renumbered. A pane goes with
    /// its last tab.
    pub(crate) fn closed(&mut self, index: usize, active: &mut usize) {
        let owner = self.owner(index);
        let several = self.count() > 1;
        self.tree.for_each_leaf(&mut |leaf| {
            leaf.take(index);
            let later = |t: usize| if t > index { t - 1 } else { t };
            leaf.tabs.iter_mut().for_each(|t| *t = later(*t));
            leaf.shown = leaf.shown.map(later);
        });
        if let Some(pane) = owner
            && several
        {
            let had_keys = pane == self.focused;
            if self.leaves()[pane].tabs.is_empty() {
                self.tree.remove(&mut { pane });
                if pane < self.focused || self.focused >= self.count() {
                    self.focused = self.focused.saturating_sub(1);
                }
            }
            if had_keys {
                self.focus(self.focused, active);
            }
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
    /// The tab the pane shows.
    pub tab: Option<usize>,
    /// Its tabs. Missing in layouts of before panes had their own.
    pub tabs: Vec<usize>,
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
        Node::Leaf(leaf) => {
            let number = |t: usize| numbers.get(t).copied().flatten();
            out.push(SavedPane {
                tab: leaf.shown.and_then(number),
                tabs: leaf.tabs.iter().filter_map(|&t| number(t)).collect(),
                ..SavedPane::default()
            });
        }
        Node::Split {
            stacked,
            ratio,
            parts,
        } => {
            out.push(SavedPane {
                split: if *stacked { 2 } else { 1 },
                ratio: *ratio,
                ..SavedPane::default()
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
    taken: &mut HashSet<usize>,
    depth: usize,
) -> Option<Node> {
    let node = saved.next()?;
    if node.split == 0 {
        *leaves += 1;
        // A tab belongs to one pane only, whatever a damaged file says.
        let mut leaf = Leaf::default();
        for tab in node.tab.into_iter().chain(node.tabs) {
            if tab < tabs && taken.insert(tab) {
                leaf.add(tab);
                if node.tab == Some(tab) {
                    leaf.shown = Some(tab);
                }
            }
        }
        return (*leaves <= MAX_PANES).then_some(Node::Leaf(leaf));
    }
    if depth >= MAX_PANES || node.split > 2 {
        return None;
    }
    let first = load_node(saved, tabs, leaves, taken, depth + 1)?;
    let second = load_node(saved, tabs, leaves, taken, depth + 1)?;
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
        if let Some(tree) = load_node(&mut nodes, restored, &mut 0, &mut HashSet::new(), 0) {
            self.panes.tree = tree;
        }
        self.panes.focused = self.panes.owner(self.active).unwrap_or(0);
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
            // Not the tab row: ticking or closing a tab there leaves the
            // keyboard where it is. Choosing one moves it.
            let hit = panes.iter().enumerate().position(|(number, (r, _))| {
                let row = self.panes.rows.get(number).copied().unwrap_or_default();
                ui.rect_contains_pointer(r.with_min_y(r.top() + row))
            });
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
            let groups = self.panes.groups();
            let count = panes.len();
            self.panes.rows.resize(count, 0.0);
            let titles: Vec<String> = self.tabs.iter().map(|t| t.title.clone()).collect();
            // A dragged tab goes to the pane it is let go over.
            let over = ui.input(|i| i.pointer.latest_pos());
            let released = ui.input(|i| i.pointer.any_released());
            if egui::DragAndDrop::has_payload_of_type::<DraggedTab>(ui.ctx())
                && let Some(at) = over
                && let Some(number) = panes.iter().position(|(rect, _)| rect.contains(at))
            {
                let colour = ui.visuals().selection.stroke.color;
                let stroke = egui::Stroke::new(2.0_f32, colour);
                let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop"));
                ui.ctx().layer_painter(layer).rect_stroke(
                    panes[number].0.shrink(1.0),
                    0.0,
                    stroke,
                    egui::StrokeKind::Inside,
                );
                if released
                    && let Some(tab) = egui::DragAndDrop::take_payload::<DraggedTab>(ui.ctx())
                {
                    self.panes.action = Some(TabAction::Move(tab.0, number));
                }
            }
            // Without it the dark ground of the window shows in a light theme.
            ui.painter().rect_filled(area, 0.0, ui.visuals().panel_fill);
            for (number, ((rect, shown), group)) in panes.iter().zip(&groups).enumerate() {
                let focused = number == self.panes.focused;
                let builder = UiBuilder::new().id_salt(("pane", number)).max_rect(*rect);
                ui.scope_builder(builder, |ui| {
                    ui.set_clip_rect(rect.intersect(ui.clip_rect()));
                    ui.horizontal_wrapped(|ui| {
                        // The pane with the keyboard.
                        if focused {
                            ui.strong(">");
                        }
                        let at = Some((number, count));
                        if let Some(action) = tab_row(ui, &mut self.tabs, group, *shown, at, texts)
                        {
                            self.panes.action = Some(action);
                        }
                    });
                    self.panes.rows[number] = ui.cursor().top() - rect.top();
                    let data = self.storage.as_ref().map(|s| &s.data);
                    let tab = shown.and_then(|t| self.tabs.get_mut(t));
                    let moved = pane(ui, number, focused, tab, &titles, data, texts);
                    if let Some(index) = moved {
                        self.panes.action = Some(TabAction::Move(index, number));
                    }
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

/// One of several panes: the terminal below its tab row.
fn pane(
    ui: &mut Ui,
    number: usize,
    focused: bool,
    tab: Option<&mut Tab>,
    titles: &[String],
    data: Option<&Data>,
    texts: &Texts,
) -> Option<usize> {
    let Some(tab) = tab else {
        // Pick what comes here.
        ui.label(texts.empty_pane);
        let mut chosen = None;
        for (index, title) in titles.iter().enumerate() {
            if ui.button(fill(texts.show_here, &[title])).clicked() {
                chosen = Some(index);
            }
        }
        return chosen;
    };
    tab.view.pane = number;
    tab.view.focused = focused;
    tab.view.show(ui, data);
    None
}
