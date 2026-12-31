//! The list of known hosts: search, grouping and quick connect.

use std::collections::BTreeSet;

use egui::{Button, Key, ScrollArea, TextEdit, Ui};
use hostlist::ssh_config::{Config, Context};
use linesender::Vendor;
use sync::State;

use crate::cli::{Target, destination_of};
use crate::console_session::{self, Address};
use crate::icons::{self, Icon};
use crate::imported::SavedHost;
use crate::lang::Texts;
use crate::netbox_source;
use crate::netbox_tree;
use crate::remote;
use crate::resolve::Environment;
use crate::storage::SharedList;
use crate::vnc_address;
use crate::workspace::tag_of;

/// The host a destination goes to, to compare with another: without the
/// scheme and port of a screen or of telnet.
fn named(destination: &str) -> String {
    match console_session::address(destination) {
        Some(Address::Telnet { host, .. }) => remote::normal(&host),
        _ => remote::normal(remote::host_of(destination).unwrap_or(destination)),
    }
}

/// A host that can be picked.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostEntry {
    pub name: String,
    pub address: String,
    /// The file that names it.
    pub folder: String,
    pub tag: String,
    /// Filled by sources that know sites.
    pub site: String,
    /// A heading below that of the folder.
    pub sub: String,
}

impl HostEntry {
    /// Production hosts are marked: the tag is `production` or ends in `-prod`.
    pub fn is_production(&self) -> bool {
        is_production(&self.tag)
    }
}

pub fn is_production(tag: &str) -> bool {
    let tag = tag.to_ascii_lowercase();
    tag == "production" || tag == "prod" || tag.ends_with("-prod")
}

/// The hosts named in the user's SSH configuration. No command in it is run.
pub fn from_ssh_config(environment: &Environment) -> Vec<HostEntry> {
    let config = Config {
        file: environment.ssh_config_file(),
        context: Context {
            home: environment.home.clone(),
            local_user: environment.local_user.clone(),
        },
        exec: &|_| None,
    };
    config
        .hosts()
        .into_iter()
        .map(|(name, file, settings)| HostEntry {
            address: settings.host_name.unwrap_or_else(|| name.clone()),
            folder: file
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default(),
            tag: settings.tag.unwrap_or_default(),
            site: String::new(),
            sub: String::new(),
            name,
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Grouping {
    #[default]
    Folder,
    Site,
    Tag,
}

/// One line of the list.
#[derive(Debug, Eq, PartialEq)]
pub enum Line {
    Group(String),
    /// A heading below a group: the group, then its own name.
    Sub(String, String),
    /// An index into the hosts.
    Host(usize),
}

/// The lines to show: the hosts matching `wanted`, under their group names.
pub fn lines(hosts: &[HostEntry], wanted: &str, grouping: Grouping) -> Vec<Line> {
    let wanted = wanted.trim().to_lowercase();
    let group = |host: &HostEntry| -> String {
        let name = match grouping {
            Grouping::Folder => &host.folder,
            Grouping::Site => &host.site,
            Grouping::Tag => &host.tag,
        };
        if name.is_empty() {
            "other".to_owned()
        } else {
            name.clone()
        }
    };
    let under = |host: &HostEntry| -> String {
        match grouping {
            Grouping::Folder => host.sub.clone(),
            Grouping::Site | Grouping::Tag => String::new(),
        }
    };
    let mut found: Vec<(String, String, usize)> = hosts
        .iter()
        .enumerate()
        // Every word has to occur somewhere.
        .filter(|(_, host)| {
            let text =
                format!("{} {} {} {}", host.name, host.address, host.tag, host.site).to_lowercase();
            wanted.split_whitespace().all(|word| text.contains(word))
        })
        .map(|(index, host)| (group(host), under(host), index))
        .collect();
    // Stable: inside a group the order of the source stays.
    found.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    let mut out = Vec::with_capacity(found.len());
    let mut current = None;
    let mut below = String::new();
    for (name, sub, index) in found {
        if current.as_ref() != Some(&name) {
            out.push(Line::Group(name.clone()));
            current = Some(name.clone());
            below.clear();
        }
        if below != sub {
            out.push(Line::Sub(name, sub.clone()));
            below = sub;
        }
        out.push(Line::Host(index));
    }
    out
}

/// What a closed heading below a group is remembered by.
fn sub_key(group: &str, name: &str) -> String {
    // A control character: no name from anywhere holds one.
    format!("{group}\u{1f}{name}")
}

/// The line of a group, which a click closes or opens.
/// What kind of thing a host is, as far as its tag and address tell.
fn device(tag: &str, address: &str) -> Icon {
    if address.starts_with("serial:") {
        return Icon::Serial;
    }
    if address.starts_with("vnc") || address.starts_with("rdp://") {
        return Icon::Screen;
    }
    // A tag may carry more than the kind, such as `vrp-prod`.
    let network = tag.split(['-', '_']).any(|part| {
        ["vrp", "comware", "ios", "nxos", "junos", "routeros"]
            .iter()
            .any(|kind| part.eq_ignore_ascii_case(kind))
    });
    if network { Icon::Network } else { Icon::Server }
}

/// The guide lines of the tree before a host: one down past its folder and,
/// below a sub-folder, one past that too, with a stub towards the host.
fn guides(ui: &Ui, row: egui::Rect, levels: &[f32], last: bool) {
    let pen = ui.visuals().widgets.noninteractive.bg_stroke;
    let painter = ui.painter();
    let gap = ui.spacing().item_spacing.y;
    let middle = row.center().y;
    for (index, &x) in levels.iter().enumerate() {
        let inner = index + 1 == levels.len();
        let bottom = if inner && last {
            middle
        } else {
            row.bottom() + gap
        };
        painter.vline(x, row.top()..=bottom, pen);
        if inner {
            painter.hline(x..=x + 6.0, middle, pen);
        }
    }
}

fn heading(
    ui: &mut Ui,
    collapsed: &mut BTreeSet<String>,
    key: &str,
    title: egui::RichText,
    indent: f32,
) {
    let mark = if collapsed.contains(key) {
        "⏵"
    } else {
        "⏷"
    };
    let mut toggle = false;
    ui.horizontal(|ui| {
        ui.add_space(indent);
        toggle |= ui.add(Button::new(mark).frame(false)).clicked();
        icons::show(ui, Icon::Folder);
        toggle |= ui.add(Button::new(title).frame(false)).clicked();
    });
    if toggle && !collapsed.remove(key) {
        collapsed.insert(key.to_owned());
    }
}

#[derive(Default)]
pub struct Sidebar {
    pub hosts: Vec<HostEntry>,
    pub search: String,
    pub quick: String,
    pub grouping: Grouping,
    /// Whose SSH configuration gives a target its tag.
    pub environment: Option<Environment>,
    /// Names of hosts, kept by the window.
    pub favourites: Vec<String>,
    pub recent: Vec<String>,
    /// Folders that are closed.
    pub collapsed: BTreeSet<String>,
    /// Put the keyboard in the field for a new connection.
    pub focus_quick: bool,
    /// A star that was clicked.
    pub toggled: Option<String>,
    /// Serial ports found by the last search.
    ports: Option<Vec<String>>,
    speed: Option<u32>,
    /// The imported, accepted NetBox and accepted shared hosts with where
    /// they go; they are the last ones in `hosts`, in this order.
    imported: Vec<(HostEntry, Target)>,
    netbox: Vec<(HostEntry, Target)>,
    /// Name, address and device type of the NetBox hosts that have one.
    made_by: Vec<(String, String, Vendor)>,
    shared: Vec<(HostEntry, Target)>,
    /// The name of such a host that was just picked: its target holds the
    /// address, not the name that favourites and recent go by.
    pub picked: Option<String>,
    /// An imported host to change, or with `true` to remove.
    pub edit: Option<(String, bool)>,
}

impl Sidebar {
    /// The hosts that come from no import, NetBox or shared list.
    pub fn configured(&self) -> &[HostEntry] {
        let outside = self.imported.len() + self.netbox.len() + self.shared.len();
        &self.hosts[..self.hosts.len().saturating_sub(outside)]
    }

    /// The hosts of the SSH configuration, instead of the earlier ones.
    pub fn set_configured(&mut self, hosts: Vec<HostEntry>) {
        let count = self.configured().len();
        self.hosts.splice(..count, hosts);
    }

    /// Put the imported hosts after the others, instead of the earlier ones.
    pub fn set_imported(&mut self, saved: &[SavedHost]) {
        let count = self.configured().len();
        self.imported = saved
            .iter()
            .map(|host| {
                // The top folder can be closed with all that is in it.
                let (folder, sub) = host.folder.split_once('/').unwrap_or((&host.folder, ""));
                let entry = HostEntry {
                    name: host.name.clone(),
                    address: host.address.clone(),
                    folder: if folder.is_empty() {
                        "import".to_owned()
                    } else {
                        folder.to_owned()
                    },
                    sub: sub.to_owned(),
                    ..HostEntry::default()
                };
                let target = Target {
                    host: host.address.clone(),
                    user: host.user.clone(),
                    port: host.port,
                    ..Target::default()
                };
                (entry, target)
            })
            .collect();
        self.rebuild(count);
    }

    /// The same for the accepted NetBox hosts.
    pub fn set_netbox(&mut self, sources: &[(&str, Vec<sync::Host>)]) {
        let count = self.configured().len();
        self.netbox.clear();
        self.made_by.clear();
        for (folder, hosts) in sources {
            self.netbox.extend(netbox_tree::entries(hosts, folder));
            self.made_by.extend(netbox_tree::devices(hosts));
        }
        self.rebuild(count);
    }

    /// The device type the maker of a NetBox host stands for. By name and
    /// address, or by address alone when all hosts there agree.
    pub(crate) fn made_by(&self, host: &str, name: &str) -> Vendor {
        let host = remote::normal(host);
        let there = || {
            self.made_by
                .iter()
                .filter(|(_, address, _)| remote::normal(address) == host)
        };
        if let Some((_, _, vendor)) = there().find(|(n, _, _)| n == name) {
            return *vendor;
        }
        let mut vendors = there().map(|(_, _, vendor)| *vendor);
        let first = vendors.next().unwrap_or_default();
        if vendors.all(|vendor| vendor == first) {
            first
        } else {
            Vendor::Other
        }
    }

    /// The same for what was accepted of the shared lists.
    pub fn set_shared(&mut self, lists: &[SharedList]) {
        let count = self.configured().len();
        self.shared = lists
            .iter()
            // What cannot be read is left out; the window of the list says so.
            .filter_map(|list| Some((list.folder.as_str(), State::from_toml(&list.state).ok()?)))
            .flat_map(|(folder, state)| {
                let entry = |host: &sync::Host| {
                    let (mut entry, target) = netbox_source::entry(host);
                    entry.folder = match (folder, host.folder.as_deref()) {
                        ("", own) => own.unwrap_or("shared").to_owned(),
                        (chosen, None) => chosen.to_owned(),
                        (chosen, Some(own)) => format!("{chosen} / {own}"),
                    };
                    (entry, target)
                };
                state.hosts().map(entry).collect::<Vec<_>>()
            })
            .collect();
        self.rebuild(count);
    }

    fn rebuild(&mut self, configured: usize) {
        self.hosts.truncate(configured);
        let outside = self.imported.iter().chain(&self.netbox).chain(&self.shared);
        self.hosts.extend(outside.map(|(entry, _)| entry.clone()));
    }

    /// Whether a shared list, which others write, gives `tag` to this host.
    pub(crate) fn shared_tag(&self, target: &Target, tag: &str) -> bool {
        let host = named(&target.host);
        self.shared.iter().any(|(entry, _)| {
            entry.tag == tag
                && [&entry.name, &entry.address]
                    .map(|n| named(n))
                    .contains(&host)
        })
    }

    /// The tag of a target: that of its source, else that of the SSH
    /// configuration, else that of a listed host of the same name or address.
    /// Production wins, whatever else names the host. It marks and logs a
    /// session; which settings or keys connect it does not come from here.
    pub(crate) fn tag_for(&self, target: &Target, tag: &str) -> String {
        if is_production(tag) {
            return tag.to_owned();
        }
        // Hosts that were imported or typed in have no tag of their own.
        let configured = self
            .environment
            .as_ref()
            .map(|environment| tag_of(environment, target))
            .unwrap_or_default();
        if is_production(&configured) {
            return configured;
        }
        let tag = if tag.is_empty() { &configured } else { tag };
        let host = named(&target.host);
        let listed: Vec<&str> = self
            .hosts
            .iter()
            .filter(|h| [&h.name, &h.address].iter().any(|n| named(n) == host))
            .map(|h| h.tag.as_str())
            .filter(|tag| !tag.is_empty())
            .collect();
        let first = (!tag.is_empty()).then_some(tag).or(listed.first().copied());
        let found = listed
            .iter()
            .copied()
            .find(|tag| is_production(tag))
            .or(first);
        found.unwrap_or_default().to_owned()
    }

    /// Draw the list; returns what was asked to be opened.
    pub fn ui(&mut self, ui: &mut Ui, texts: &Texts) -> Option<(Target, String)> {
        let mut chosen = None;
        let quick = TextEdit::singleline(&mut self.quick).hint_text(texts.quick_hint);
        let label = ui.label(texts.quick_connect);
        let field = ui.add(quick).labelled_by(label.id);
        if std::mem::take(&mut self.focus_quick) {
            field.request_focus();
        }
        if field.lost_focus()
            && ui.input(|i| i.key_pressed(Key::Enter))
            && let Some(target) = destination_of(self.quick.trim())
        {
            chosen = Some((target, String::new()));
            self.quick.clear();
        }
        ui.collapsing(texts.serial_port, |ui| {
            let mut speed = self.speed.unwrap_or(9600);
            egui::ComboBox::from_id_salt("speed")
                .selected_text(speed.to_string())
                .show_ui(ui, |ui| {
                    for &rate in console::serial::COMMON_BAUD_RATES {
                        ui.selectable_value(&mut speed, rate, rate.to_string());
                    }
                });
            self.speed = Some(speed);
            if ui.button(texts.serial_refresh).clicked() {
                let found = console::serial::ports().unwrap_or_default();
                self.ports = Some(found.iter().map(|p| p.display().to_string()).collect());
            }
            if self.ports.as_ref().is_some_and(Vec::is_empty) {
                ui.label(texts.serial_none);
            }
            for port in self.ports.iter().flatten() {
                if ui.button(port).clicked() {
                    let target = Target {
                        host: format!("serial:{port}@{speed}"),
                        ..Target::default()
                    };
                    chosen = Some((target, String::new()));
                }
            }
        });
        let label = ui.label(texts.search_hosts);
        ui.add(TextEdit::singleline(&mut self.search))
            .labelled_by(label.id);
        ui.horizontal(|ui| {
            ui.label(texts.group_by);
            ui.selectable_value(&mut self.grouping, Grouping::Folder, texts.group_file);
            ui.selectable_value(&mut self.grouping, Grouping::Site, texts.group_site);
            ui.selectable_value(&mut self.grouping, Grouping::Tag, texts.group_tag);
        });
        ui.separator();
        let mut lines = lines(&self.hosts, &self.search, self.grouping);
        // Above the groups, unless searching.
        if self.search.trim().is_empty() {
            let pick = |title: &str, names: &[String]| -> Vec<Line> {
                let found: Vec<Line> = names
                    .iter()
                    // Every host of that name: the first could be another machine.
                    .flat_map(|name| {
                        let hosts = self.hosts.iter().enumerate();
                        hosts.filter_map(move |(at, h)| (&h.name == name).then_some(Line::Host(at)))
                    })
                    .collect();
                let title = (!found.is_empty()).then(|| Line::Group(title.to_owned()));
                title.into_iter().chain(found).collect()
            };
            let mut first = pick(texts.favourites, &self.favourites);
            first.extend(pick(texts.recent, &self.recent));
            lines.splice(0..0, first);
        }
        // Closed folders hide their hosts; a search shows everything.
        if self.search.trim().is_empty() {
            let mut closed = false;
            let mut below = false;
            lines.retain(|line| match line {
                Line::Group(name) => {
                    closed = self.collapsed.contains(name);
                    below = false;
                    true
                }
                Line::Sub(group, name) => {
                    below = self.collapsed.contains(&sub_key(group, name));
                    !closed
                }
                Line::Host(_) => !closed && !below,
            });
        }
        let height = ui.spacing().interact_size.y;
        let first = self.configured().len();
        // Only the visible lines are built, so a long list costs little.
        ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            height,
            lines.len(),
            |ui, visible| {
                for (at, line) in visible.clone().zip(&lines[visible]) {
                    match line {
                        Line::Group(group) => {
                            let name = if group == "other" { texts.other } else { group };
                            let title = egui::RichText::new(name).strong();
                            heading(ui, &mut self.collapsed, group, title, 0.0);
                        }
                        Line::Sub(group, name) => {
                            let key = sub_key(group, name);
                            let title = egui::RichText::new(name);
                            heading(ui, &mut self.collapsed, &key, title, 8.0);
                        }
                        Line::Host(index) => {
                            let host = &self.hosts[*index];
                            ui.horizontal(|ui| {
                                let left = ui.cursor().min.x;
                                let row = egui::Rect::from_min_size(
                                    ui.cursor().min,
                                    egui::vec2(0.0, height),
                                );
                                let last = !matches!(lines.get(at + 1), Some(Line::Host(_)));
                                let levels: &[f32] = if host.sub.is_empty() {
                                    &[left + 4.0]
                                } else {
                                    &[left + 4.0, left + 12.0]
                                };
                                guides(ui, row, levels, last);
                                let star = if self.favourites.contains(&host.name) {
                                    "★"
                                } else {
                                    "☆"
                                };
                                let indent = if host.sub.is_empty() { 8.0 } else { 16.0 };
                                ui.add_space(indent);
                                if ui.add(Button::new(star).frame(false)).clicked() {
                                    self.toggled = Some(host.name.clone());
                                }
                                icons::show(ui, device(&host.tag, &host.address));
                                // With the address when the name alone does not
                                // say which machine.
                                let twice = self
                                    .hosts
                                    .iter()
                                    .any(|h| h.name == host.name && h.address != host.address);
                                let mut name = egui::RichText::new(if twice {
                                    format!("{} ({})", host.name, host.address)
                                } else {
                                    host.name.clone()
                                });
                                if host.is_production() {
                                    name = name
                                        .color(egui::Color32::WHITE)
                                        .background_color(crate::workspace::PRODUCTION);
                                }
                                let button = ui
                                    .selectable_label(false, name)
                                    .on_hover_text(&host.address);
                                let mut screen = false;
                                let imported = index
                                    .checked_sub(first)
                                    .is_some_and(|at| at < self.imported.len());
                                if cfg!(feature = "vnc") || imported {
                                    button.context_menu(|ui| {
                                        if cfg!(feature = "vnc") {
                                            screen = ui.button(texts.vnc_open).clicked();
                                        }
                                        if imported {
                                            for (text, remove) in
                                                [(texts.host_edit, false), (texts.delete, true)]
                                            {
                                                if ui.button(text).clicked() {
                                                    self.edit = Some((host.name.clone(), remove));
                                                }
                                            }
                                        }
                                    });
                                }
                                // One click only marks the line, so that nothing connects by
                                // accident; the keyboard opens with Enter.
                                let entered = button.has_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if button.double_clicked() || entered || screen {
                                    let outside = index.checked_sub(first).and_then(|at| {
                                        let outside = self.imported.iter().chain(&self.netbox);
                                        outside.chain(&self.shared).nth(at)
                                    });
                                    // A screen target holds the address too.
                                    self.picked =
                                        (outside.is_some() || screen).then(|| host.name.clone());
                                    let outside = outside.map(|(_, target)| target.clone());
                                    let mut target = outside.unwrap_or_else(|| Target {
                                        host: host.name.clone(),
                                        ..Target::default()
                                    });
                                    if screen {
                                        // The port stays: it is that of SSH.
                                        target.host = vnc_address::tunnelled(&target.host);
                                    }
                                    chosen = Some((target, host.tag.clone()));
                                }
                            });
                        }
                    }
                }
            },
        );
        chosen
    }
}

#[cfg(test)]
mod import_tree_tests {
    use super::*;

    #[test]
    fn imported_folders_make_a_tree() {
        let saved = |name: &str, folder: &str| SavedHost {
            name: name.to_owned(),
            folder: folder.to_owned(),
            address: "192.0.2.1".to_owned(),
            ..SavedHost::default()
        };
        let mut sidebar = Sidebar::default();
        sidebar.set_imported(&[
            saved("b", "site/core/lab"),
            saved("a", "site"),
            saved("c", ""),
        ]);
        let shown: Vec<String> = lines(&sidebar.hosts, "", Grouping::Folder)
            .iter()
            .map(|line| match line {
                Line::Group(name) => name.clone(),
                Line::Sub(_, name) => format!(" {name}"),
                Line::Host(at) => format!("- {}", sidebar.hosts[*at].name),
            })
            .collect();
        assert_eq!(shown, ["import", "- c", "site", "- a", " core/lab", "- b"]);
    }
}
