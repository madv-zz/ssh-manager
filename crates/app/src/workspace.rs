//! The whole window: the host list, the tabs and the terminal of the open tab.

use highlight::Highlighter;
use std::time::{Duration, Instant, SystemTime};

use egui::{CentralPanel, Color32, Key, Modifiers, Panel, RichText, Ui};
use hostlist::ssh_config::{Config, Context, Settings};
use linesender::Vendor;

use crate::aliases_window::AliasesWindow;
use crate::cli::Target;
use crate::detach::Desk;
use crate::gate::{Choice, Gate, describe};
use crate::host_edit::HostEdit;
use crate::icons;
use crate::import_window::ImportWindow;
use crate::keys_window::KeysWindow;
use crate::lang::{Texts, fill};
use crate::logging::{self, LogsWindow, SessionLog};
use crate::multi::{self, Multi};
use crate::netbox_window::NetboxWindow;
use crate::panes::Panes;
use crate::prefs::{Language, Prefs, Profile, TextSize};
use crate::profiles::{self, HostProfile, Shown};
use crate::profiles_window::ProfilesWindow;
use crate::remote;
use crate::resolve::Environment;
use crate::screen_lock::ScreenLock;
use crate::session::Session;
use crate::shared_window::SharedWindow;
use crate::sidebar::{self, Sidebar};
use crate::snippets::SnippetsWindow;
use crate::storage::{Appearance, Exception, Storage, StoredKey, StoredPassword, used};
use crate::updates::Updates;
use crate::window::{View, dialog};
use crate::wipe_window::WipeWindow;
use crate::wizard::{self, Outcome, Sources, Step, Wizard};

const LOCK_AFTER: Duration = Duration::from_secs(15 * 60);
/// The wall clock running this far ahead of the steady one means the computer
/// slept.
const SLEPT: Duration = Duration::from_secs(60);

/// The setup and the vault stand in a column in the middle of the window.
fn column<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let width = 560.0_f32.min(ui.available_width());
    let side = (ui.available_width() - width) / 2.0;
    ui.add_space(48.0);
    ui.horizontal_top(|ui| {
        ui.add_space(side);
        ui.vertical(|ui| {
            ui.set_width(width);
            contents(ui)
        })
        .inner
    })
    .inner
}

pub(crate) const PRODUCTION: Color32 = Color32::from_rgb(0xb0, 0x20, 0x20);

pub struct Tab {
    pub title: String,
    pub target: Option<Target>,
    pub production: bool,
    pub view: View,
}

/// What a new session takes from the window.
pub struct Extras {
    pub language: Language,
    pub known_hosts: String,
    pub keys: Vec<StoredKey>,
    pub passwords: Vec<StoredPassword>,
    pub exceptions: Vec<Exception>,
    pub vnc_exceptions: Vec<Exception>,
    pub profiles: Vec<HostProfile>,
    /// How the host of this session was picked.
    pub shown: Shown,
    pub read_ssh_config: bool,
    /// Only for a tab the user connected again with X11 forwarding.
    pub x11: bool,
}

/// Starts a session for a target; tests use one that only records.
pub type Connect = Box<dyn FnMut(&Target, Extras) -> Session>;

pub struct Workspace {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub sidebar: Sidebar,
    pub prefs: Prefs,
    /// Ask once which program the user is used to.
    pub ask_profile: bool,
    /// The text size the style was last set to.
    sized: Option<TextSize>,
    /// The setup of the first start, while it is busy.
    pub wizard: Option<Wizard>,
    /// Shown before anything else when there is a data directory.
    pub gate: Option<Gate>,
    pub storage: Option<Storage>,
    /// Something about storing that the user has to know.
    pub notice: Option<String>,
    pub keys: KeysWindow,
    pub commands: SnippetsWindow,
    pub logs: LogsWindow,
    pub import: ImportWindow,
    pub shared: SharedWindow,
    pub netbox: NetboxWindow,
    pub profiles: ProfilesWindow,
    pub aliases: AliasesWindow,
    pub host_edit: HostEdit,
    pub panes: Panes,
    multi: Multi,
    /// The layout of the last time is back, or there was none.
    restored: bool,
    pub wipe: WipeWindow,
    pub updates: Updates,
    /// The vault content changed and has to be written.
    pub(crate) dirty: bool,
    /// The last save did not reach the disk.
    save_failed: bool,
    /// Lock after this long without keys or mouse.
    pub lock_after: Duration,
    /// Locks when the screen of the computer does.
    pub screen_lock: Option<ScreenLock>,
    /// When the user last did something, on both clocks.
    active_at: (Instant, SystemTime),
    saved_appearance: Option<Appearance>,
    pub(crate) connect: Connect,
    /// What is typed in the send bar.
    pub(crate) sending: String,
}

impl Workspace {
    pub fn new(connect: Connect) -> Self {
        Self {
            sending: String::new(),
            tabs: Vec::new(),
            active: 0,
            sidebar: Sidebar::default(),
            prefs: Prefs::default(),
            ask_profile: false,
            wizard: None,
            sized: None,
            gate: None,
            storage: None,
            notice: None,
            keys: KeysWindow::default(),
            commands: SnippetsWindow::default(),
            logs: LogsWindow::default(),
            import: ImportWindow::default(),
            shared: SharedWindow::default(),
            netbox: NetboxWindow::default(),
            profiles: ProfilesWindow::default(),
            aliases: AliasesWindow::default(),
            host_edit: HostEdit::default(),
            panes: Panes::default(),
            multi: Multi::default(),
            restored: false,
            wipe: WipeWindow::default(),
            updates: Updates::default(),
            dirty: false,
            save_failed: false,
            lock_after: LOCK_AFTER,
            screen_lock: None,
            active_at: (Instant::now(), SystemTime::now()),
            saved_appearance: None,
            connect,
        }
    }

    /// Open a new tab with a session to `target`.
    /// The tag of the host decides the mark for production and the kind of
    /// device for sending line by line.
    pub fn open(&mut self, target: Target, tag: &str) {
        let name = profiles::bare(&target.host);
        self.open_as(target, name, tag);
    }

    /// The same for a host picked from the list under `name`.
    fn open_as(&mut self, target: Target, name: String, tag: &str) {
        let shown = Shown {
            name,
            tag: tag.to_owned(),
        };
        let mut view = View {
            screen: remote::host_of(&target.host).is_some(),
            ..View::default()
        };
        let tag = self.sidebar.tag_for(&target, tag);
        let tag = tag.as_str();
        #[cfg(feature = "rdp")]
        {
            view.desktop = crate::desktop::Desktop::of(&target, tag).map(Box::new);
        }
        if self.gate.is_none() && !view.is_desktop() {
            let extras = Extras {
                shown: shown.clone(),
                ..self.extras()
            };
            view.session = Some((self.connect)(&target, extras));
        }
        view.lines.vendor = self.vendor_for(&target, &shown, tag);
        view.saved.shown = shown;
        tag.clone_into(&mut view.saved.tag);
        view.highlighter = Some(Highlighter::new(view.lines.vendor));
        let production = sidebar::is_production(tag);
        if let Some(storage) = &mut self.storage {
            let user = target.user.as_deref().unwrap_or_default();
            storage
                .data
                .note(format!("session opened: {user}@{}", target.host));
            self.dirty = true;
        }
        if !view.is_desktop() {
            self.start_log(&mut view, &target.host, tag);
        }
        self.add(Tab {
            title: title_of(&target),
            target: Some(target),
            production,
            view,
        });
    }

    pub fn add(&mut self, tab: Tab) {
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
    }

    /// Closing drops the session, which hangs up, and frees the scrollback.
    pub fn close(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if self.active > index || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.panes.closed(index, &mut self.active);
    }

    /// Start the session of an ended tab again. Nothing typed is repeated.
    fn reconnect(&mut self, index: usize) {
        self.reconnect_with(index, false);
    }

    fn reconnect_with(&mut self, index: usize, x11: bool) {
        #[cfg(feature = "rdp")]
        if let Some(view) = self.tabs.get_mut(index).map(|tab| &mut tab.view)
            && let Some(desktop) = &mut view.desktop
        {
            desktop.restart();
            view.ended = false;
            return;
        }
        let extras = Extras {
            x11,
            ..self.extras_for(index)
        };
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let Some(target) = &tab.target else { return };
        tab.view.session = Some((self.connect)(target, extras));
        tab.view.ended = false;
        tab.view.encryption = None;
        tab.view.offers.clear();
        tab.view.multi.off();
        // Nothing meant for the old session goes to the new one.
        tab.view.tunnels.ended();
        tab.view.lines.new_session();
        tab.view.question = None;
        tab.view.to_paste = None;
        // A new session gets a log of its own.
        tab.view.log = None;
        if let Some(storage) = &mut self.storage {
            match SessionLog::start(storage, &target.host, &tab.view.saved.tag) {
                Some(Ok(log)) => tab.view.log = Some(log),
                Some(Err(error)) => tab.view.status = error,
                None => {}
            }
        }
        tab.view.files = None;
        #[cfg(feature = "vnc")]
        {
            tab.view.vnc = None;
        }
        tab.view.status.clear();
        let line = format!("\r\n--- {} ---\r\n", self.prefs.texts().connecting_again);
        tab.view.terminal.feed(line.as_bytes());
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        ui.ctx().set_theme(self.prefs.theme);
        if self.sized != Some(self.prefs.text_size) {
            self.sized = Some(self.prefs.text_size);
            self.prefs.text_size.apply(ui.ctx());
            ui.ctx().request_repaint();
        }
        if self.wipe.report.is_some() {
            let texts = self.prefs.texts();
            CentralPanel::default().show_inside(ui, |ui| self.wipe.done(ui, texts));
            return;
        }
        self.watch_idle(ui);
        // Before the vault is made, and after it is open.
        let setting_up = match &self.wizard {
            Some(wizard) if wizard.step == Step::Look => true,
            Some(wizard) => wizard.step != Step::Vault && self.gate.is_none(),
            None => false,
        };
        if setting_up {
            self.set_up(ui);
            return;
        }
        if self.gate.is_some() {
            // Sessions go on while the vault is locked.
            for tab in &mut self.tabs {
                tab.view.receive(ui);
                tab.view.release_screen();
            }
            self.updates.reminder(ui, self.prefs.texts());
            self.unlock(ui);
            self.updates.show(ui, self.prefs.texts());
            self.show_wipe(ui);
            return;
        }
        // A dialog of the program takes the input away from a remote screen.
        let blocked = self.keys.open
            || self.commands.open
            || self.logs.open
            || self.import.open
            || self.shared.open
            || self.netbox.open
            || self.profiles.open
            || self.aliases.open
            || self.host_edit.is_open()
            || self.updates.open
            || self.wipe.open;
        for tab in &mut self.tabs {
            tab.view.prefs = self.prefs;
            tab.view.can_remember = self.storage.is_some();
            tab.view.blocked = blocked;
            tab.view.receive(ui);
        }
        self.shortcuts(ui);
        self.updates.reminder(ui, self.prefs.texts());
        if let Some(notice) = self.notice.clone() {
            let close = self.prefs.texts().close;
            Panel::top("notice").show_inside(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(notice);
                    if ui.button(close).clicked() {
                        self.notice = None;
                    }
                });
            });
        }
        self.bars(ui);
        let chosen = Panel::left("hosts")
            .default_size(200.0)
            .show_inside(ui, |ui| {
                let texts = self.prefs.texts();
                CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show_inside(ui, |ui| self.sidebar.ui(ui, texts))
                    .inner
            })
            .inner;
        if let Some((target, tag)) = chosen {
            let picked = self.sidebar.picked.take();
            let name = picked.unwrap_or_else(|| target.host.clone());
            let shown = profiles::bare(&name);
            used(&mut self.sidebar.recent, &name);
            if let Some(storage) = &mut self.storage {
                storage.data.used(&name);
                self.dirty = true;
            }
            self.open_as(target, shown, &tag);
        }
        if let Some((name, remove)) = self.sidebar.edit.take()
            && let Some(storage) = &self.storage
            && let Some(host) = storage.data.imported.iter().find(|h| h.name == name)
        {
            self.host_edit.open(host, remove);
        }
        if let Some(name) = self.sidebar.toggled.take() {
            let favourites = &mut self.sidebar.favourites;
            match favourites.iter().position(|f| *f == name) {
                Some(at) => {
                    favourites.remove(at);
                }
                None => favourites.push(name),
            }
            if let Some(storage) = &mut self.storage {
                storage.data.favourites.clone_from(favourites);
                self.dirty = true;
            }
        }
        if !self.tabs.is_empty() {
            self.tab_bar(ui);
        }
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            if index != self.active {
                tab.view.release_screen();
            }
        }
        self.panes.sync(self.active, self.tabs.len());
        let (tabs, texts) = (&mut self.tabs, self.prefs.texts());
        self.multi.prepare(ui, tabs, self.active, texts);
        let data = self.storage.as_ref().map(|storage| &storage.data);
        crate::aliases::prepare(data, tabs, self.active);
        if !self.tabs.is_empty() {
            self.show_panes(ui);
            self.multi.apply(ui, &mut self.tabs, self.active, texts);
        }
        // Only now: what was typed this frame was for the tab in front then.
        if let Some(action) = self.panes.action.take() {
            self.tab_action(action);
            ui.ctx().request_repaint();
        }
        // A window of its own stays when another tab comes in front.
        let detached = Desk::installed(ui.ctx());
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            let front = index == self.active;
            if !front && !detached {
                continue;
            }
            let texts = tab.view.prefs.texts();
            if let Some(files) = &mut tab.view.files {
                files.show(ui, &tab.title, tab.production, front, texts);
                for note in files.take_notes() {
                    if let Some(storage) = &mut self.storage {
                        storage.data.note(format!("sftp on {}: {note}", tab.title));
                        self.dirty = true;
                    }
                }
                if files.closed {
                    // Closing it cancels what it was doing.
                    tab.view.files = None;
                }
            }
        }
        if self.tabs.get(self.active).is_none() {
            CentralPanel::default().show_inside(ui, |ui| {
                ui.label(self.prefs.texts().pick_host);
            });
        }
        self.add_exceptions();
        // Not while a session may be asking something.
        if self.ask_profile && self.tabs.is_empty() {
            self.profile_question(ui);
        }
        if let Some(storage) = &mut self.storage
            && self.keys.open
        {
            let texts = self.prefs.texts();
            let environment = self.sidebar.environment.as_ref();
            self.dirty |= self.keys.show(ui, storage, environment, texts);
        }
        self.show_tunnels(ui);
        self.show_commands(ui);
        self.show_logs(ui);
        self.show_import(ui);
        if self.shared.open {
            self.shared.surroundings = Some(self.surroundings());
        }
        if let Some(storage) = &mut self.storage
            && self.shared.open
        {
            self.shared.language = self.prefs.language;
            self.shared.scratch = Some(storage.directory().to_owned());
            if self.shared.show(ui, &mut storage.data, self.prefs.texts()) {
                self.sidebar.set_shared(&storage.data.shared);
                self.dirty = true;
            }
        }
        self.show_netbox(ui);
        self.show_host_edit(ui);
        self.show_profiles(ui);
        self.show_aliases(ui);
        self.updates.show(ui, self.prefs.texts());
        self.show_wipe(ui);
        if std::mem::take(&mut self.keys.lock) {
            self.lock();
        }
        self.store();
    }

    /// Keep the exceptions added under a terminal, and connect again.
    fn add_exceptions(&mut self) {
        for index in 0..self.tabs.len() {
            let Some(exception) = self.tabs[index].view.allowed.take() else {
                continue;
            };
            let Some(storage) = &mut self.storage else {
                continue;
            };
            storage.data.note(format!(
                "exception added for {} until {} ({}): {}",
                exception.hosts,
                exception.until,
                exception.algorithms.join(", "),
                exception.reason
            ));
            storage.data.exceptions.push(exception);
            self.dirty = true;
            self.reconnect_with(index, false);
        }
    }

    fn show_tunnels(&mut self, ui: &Ui) {
        let texts = self.prefs.texts();
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        tab.view.tunnels.show(ui, &tab.title, texts);
        if std::mem::take(&mut tab.view.tunnels.x11_wanted) {
            self.reconnect_with(self.active, true);
        }
    }

    /// Lock after a time without input, after the computer slept, or when its
    /// screen was locked.
    fn watch_idle(&mut self, ui: &Ui) {
        let (steady, wall) = self.active_at;
        let idle = steady.elapsed();
        let by_wall = wall.elapsed().unwrap_or_default();
        let slept = by_wall.saturating_sub(idle) > SLEPT;
        let screen = self.screen_lock.as_ref().is_some_and(ScreenLock::take);
        // Typing in a tool window counts too.
        if Desk::used(ui.ctx()) {
            self.active_at = (Instant::now(), SystemTime::now());
        }
        let away = idle >= self.lock_after || slept || screen;
        // Also on the lock screen, where the overview can be asked for.
        if away && self.wipe.holds_secrets() {
            self.wipe.forget();
        }
        if away && self.storage.is_some() {
            self.lock();
        }
        if ui.input(|i| !i.events.is_empty()) {
            self.active_at = (Instant::now(), SystemTime::now());
        }
        let holds = self.storage.is_some() || self.wipe.holds_secrets();
        if let Some(screen_lock) = &self.screen_lock {
            screen_lock.arm(holds);
        }
        if holds {
            let left = self.lock_after.saturating_sub(self.active_at.0.elapsed());
            ui.ctx().request_repaint_after(left);
        }
    }

    /// Forget the vault until the password is given again.
    pub fn lock(&mut self) {
        self.store();
        let Some(storage) = self.storage.take() else {
            return;
        };
        let directory = storage.directory().to_owned();
        // What did not reach the disk is kept, sealed, until it does.
        let mut unsaved = None;
        if std::mem::take(&mut self.save_failed) {
            match storage.into_unsaved() {
                Ok(kept) => unsaved = Some(kept),
                Err(error) => self.notice = Some(describe(&error, self.prefs.texts())),
            }
        } else {
            drop(storage);
        }
        for tab in &mut self.tabs {
            tab.view.multi.off();
            tab.view.typing.forget();
            // Nothing types while nobody can stop it.
            tab.view.lines.pause();
            tab.view.to_paste = None;
            tab.view.release_screen();
            tab.view.tunnels.lock();
            #[cfg(feature = "rdp")]
            if let Some(desktop) = &mut tab.view.desktop {
                desktop.forget();
            }
        }
        let mut gate = Gate::locked(directory);
        gate.unsaved = unsaved;
        self.gate = Some(gate);
        self.keys = KeysWindow::default();
        self.commands = SnippetsWindow::default();
        self.logs = LogsWindow::default();
        self.import = ImportWindow::default();
        self.shared = SharedWindow::default();
        self.netbox = NetboxWindow::default();
        self.profiles = ProfilesWindow::default();
        self.aliases = AliasesWindow::default();
        self.host_edit = HostEdit::default();
        self.wipe.forget();
        self.sidebar.set_imported(&[]);
        self.sidebar.set_netbox(&[]);
        self.sidebar.set_shared(&[]);
        self.sidebar.favourites.clear();
        self.sidebar.recent.clear();
    }

    /// A chosen command goes into the line panel of the active tab, to be
    /// looked at and sent by hand.
    fn show_commands(&mut self, ui: &Ui) {
        let texts = self.prefs.texts();
        let Some(storage) = &mut self.storage else {
            return;
        };
        if !self.commands.open {
            return;
        }
        let outcome = self.commands.show(ui, &mut storage.data, texts);
        self.dirty |= outcome.changed;
        if let Some(text) = outcome.chosen
            && let Some(tab) = self.tabs.get_mut(self.active)
        {
            tab.view.lines.load(&text);
        }
    }

    fn start_log(&mut self, view: &mut View, host: &str, tag: &str) {
        let Some(storage) = &mut self.storage else {
            return;
        };
        match SessionLog::start(storage, host, tag) {
            Some(Ok(log)) => view.log = Some(log),
            Some(Err(error)) => view.status = error,
            None => {}
        }
        self.dirty = true;
    }

    fn show_logs(&mut self, ui: &Ui) {
        let texts = self.prefs.texts();
        if let Some(storage) = &mut self.storage
            && self.logs.open
        {
            self.dirty |= self.logs.show(ui, storage, texts);
        }
    }

    fn show_import(&mut self, ui: &Ui) {
        let texts = self.prefs.texts();
        if self.import.open {
            self.import.surroundings = Some(self.surroundings());
        }
        let Some(storage) = &mut self.storage else {
            return;
        };
        let known = self.sidebar.configured();
        if self.import.open && self.import.show(ui, &mut storage.data, known, texts) {
            self.sidebar.set_imported(&storage.data.imported);
            self.dirty = true;
        }
    }

    fn show_host_edit(&mut self, ui: &Ui) {
        let texts = self.prefs.texts();
        let Some(storage) = &mut self.storage else {
            return;
        };
        let taken: Vec<&str> = self.sidebar.hosts.iter().map(|h| h.name.as_str()).collect();
        if self.host_edit.show(ui, &mut storage.data, &taken, texts) {
            self.sidebar.set_imported(&storage.data.imported);
            self.sidebar.favourites.clone_from(&storage.data.favourites);
            self.sidebar.recent.clone_from(&storage.data.recent);
            self.dirty = true;
        }
    }

    fn show_netbox(&mut self, ui: &Ui) {
        let texts = self.prefs.texts();
        if let Some(storage) = &mut self.storage
            && self.netbox.open
            && self.netbox.show(ui, &mut storage.data, texts)
        {
            self.sidebar
                .set_netbox(&crate::netbox_source::listed(&storage.data.netboxes));
            self.dirty = true;
        }
    }

    fn show_profiles(&mut self, ui: &Ui) {
        let texts = self.prefs.texts();
        if let Some(storage) = &mut self.storage
            && self.profiles.open
        {
            let hosts = &self.sidebar.hosts;
            self.dirty |= self.profiles.show(ui, &mut storage.data, hosts, texts);
        }
    }

    fn show_aliases(&mut self, ui: &Ui) {
        let texts = self.prefs.texts();
        if let Some(storage) = &mut self.storage
            && self.aliases.open
        {
            self.dirty |= self.aliases.show(ui, &mut storage.data.aliases, texts);
        }
    }

    /// The device type: what the tag says, else what a profile says. A tag of a
    /// shared list comes after the user's profile.
    pub(crate) fn vendor_for(&self, target: &Target, shown: &Shown, tag: &str) -> Vendor {
        let vendor = Vendor::from_tag(tag);
        let Some(storage) = &self.storage else {
            return vendor;
        };
        let host = profiles::bare(&target.host);
        let environment = self.sidebar.environment.as_ref();
        let settings = environment.map(|environment| settings_of(environment, target));
        let (address, configured) = settings.map_or((None, None), |s| (s.host_name, s.tag));
        // The same tag in the user's configuration makes it the user's own.
        let own = configured.as_deref() == Some(tag) || !self.sidebar.shared_tag(target, tag);
        if own && vendor != Vendor::Other {
            return vendor;
        }
        let tag = configured
            .filter(|tag| !tag.is_empty())
            .unwrap_or_else(|| shown.tag.clone());
        let known = [&shown.name, &host, address.as_deref().unwrap_or_default()];
        profiles::defaults(&storage.data.profiles, &known, &tag)
            .device
            // Then the tag of the list, and last what NetBox says about who
            // made it.
            .or(Some(vendor).filter(|vendor| *vendor != Vendor::Other))
            .unwrap_or_else(|| self.sidebar.made_by(&host, &shown.name))
    }

    /// What a new session of this tab takes from the window.
    pub(crate) fn extras_for(&self, index: usize) -> Extras {
        let shown = self.tabs.get(index).map(|tab| tab.view.saved.shown.clone());
        Extras {
            shown: shown.unwrap_or_default(),
            ..self.extras()
        }
    }

    pub(crate) fn extras(&self) -> Extras {
        Extras {
            x11: false,
            shown: Shown::default(),
            profiles: self
                .storage
                .as_ref()
                .map(|s| s.data.profiles.clone())
                .unwrap_or_default(),
            language: self.prefs.language,
            read_ssh_config: self.prefs.ssh_config,
            keys: self
                .storage
                .as_ref()
                .map(|s| s.data.keys.clone())
                .unwrap_or_default(),
            passwords: self
                .storage
                .as_ref()
                .map(|s| s.data.passwords.clone())
                .unwrap_or_default(),
            exceptions: self
                .storage
                .as_ref()
                .map(|s| s.data.exceptions.clone())
                .unwrap_or_default(),
            vnc_exceptions: self
                .storage
                .as_ref()
                .map(|s| s.data.vnc_exceptions.clone())
                .unwrap_or_default(),
            known_hosts: self
                .storage
                .as_ref()
                .map(|s| s.data.known_hosts.clone())
                .unwrap_or_default(),
        }
    }

    /// Show the first screen of a data directory.
    pub fn use_data(&mut self, directory: std::path::PathBuf) {
        Appearance::read(&directory).apply(&mut self.prefs);
        // What a git source left when the program was stopped in the middle.
        #[cfg(feature = "git")]
        sync::remove_leftovers(&directory);
        self.wipe.directory = Some(directory.clone());
        self.updates.data = Some(directory.clone());
        self.gate = Some(Gate::new(directory));
    }

    /// Only ever on the user's own click: close everything here, then destroy.
    fn show_wipe(&mut self, ui: &Ui) {
        let texts = self.prefs.texts();
        if !self.wipe.open || !self.wipe.show(ui, self.storage.as_ref(), texts) {
            return;
        }
        // Sessions and their logs end, and the vault is let go. Nothing is
        // saved from here on.
        self.tabs.clear();
        self.active = 0;
        // Waits for a fetch from a repository, which writes into the data.
        self.shared = SharedWindow::default();
        let open = self.storage.take().is_some();
        // An update must not write after this.
        self.updates.stop();
        if let Some(gate) = &mut self.gate {
            gate.unsaved = None;
        }
        self.wipe.destroy(texts);
        if self.wipe.report.is_none()
            && open
            && let Some(directory) = &self.wipe.directory
        {
            self.gate = Some(Gate::locked(directory.clone()));
        }
        ui.ctx().request_repaint();
    }

    /// Call after `use_data`: ask what was not asked before.
    pub fn start_setup(&mut self) {
        let Some(directory) = &self.wipe.directory else {
            return;
        };
        if self.prefs.set_up {
            return;
        }
        self.wizard = Some(if Storage::exists(directory) {
            Wizard::only_hosts()
        } else {
            Wizard::new()
        });
    }

    /// This user's surroundings, with the choice about the SSH configuration.
    fn surroundings(&self) -> Environment {
        let environment = self.sidebar.environment.clone();
        Environment {
            read_ssh_config: self.prefs.ssh_config,
            ..environment.unwrap_or_else(Environment::of_this_user)
        }
    }

    /// Read the hosts of the SSH configuration, or take them out of the list.
    pub fn set_ssh_config(&mut self, read: bool) {
        self.prefs.ssh_config = read;
        self.prefs.set_up = true;
        if let Some(environment) = &mut self.sidebar.environment {
            environment.read_ssh_config = read;
            let hosts = sidebar::from_ssh_config(environment);
            self.sidebar.set_configured(hosts);
        }
    }

    fn set_up(&mut self, ui: &mut Ui) {
        let stored = self.storage.is_some();
        let Some(wizard) = &mut self.wizard else {
            return;
        };
        let prefs = &mut self.prefs;
        let outcome = CentralPanel::default()
            .show_inside(ui, |ui| column(ui, |ui| wizard.ui(ui, prefs, stored)))
            .inner;
        let sources = match outcome {
            Outcome::Busy => return,
            Outcome::Finish => wizard.sources,
            // Leaving changes nothing that was chosen before.
            Outcome::Skipped => Sources {
                ssh_config: self.prefs.ssh_config,
                ..Sources::default()
            },
        };
        self.wizard = None;
        self.ask_profile = false;
        self.set_ssh_config(sources.ssh_config);
        if self.storage.is_some() {
            self.import.open |= sources.import;
            self.netbox.open |= sources.netbox;
            self.shared.open |= sources.shared;
            self.dirty = true;
        }
        self.store();
        // Still before the vault: unlocking it starts them.
        if self.gate.is_none() {
            self.start_waiting();
        }
        ui.ctx().request_repaint();
    }

    fn unlock(&mut self, ui: &mut Ui) {
        let texts = self.prefs.texts();
        let setting_up = self.wizard.as_ref().is_some_and(|w| w.step == Step::Vault);
        let choice = CentralPanel::default()
            .show_inside(ui, |ui| {
                column(ui, |ui| {
                    if setting_up {
                        wizard::heading(ui, texts, Step::Vault);
                    }
                    let choice = self.gate.as_mut().and_then(|gate| gate.ui(ui, texts));
                    ui.separator();
                    // These work without the password.
                    self.updates.open |= ui.button(texts.updates).clicked();
                    self.wipe.open |= ui.button(texts.wipe_all).clicked();
                    choice
                })
            })
            .inner;
        let Some(choice) = choice else { return };
        self.gate = None;
        if let Some(wizard) = &mut self.wizard
            && wizard.step == Step::Vault
        {
            wizard.step = Step::Program;
        }
        if let Choice::Opened(storage) = choice {
            match storage.data.profile() {
                Some(profile) => {
                    self.prefs.profile = profile;
                    self.ask_profile = false;
                }
                None => self.ask_profile = true,
            }
            if storage.recovered() {
                self.notice = Some(texts.vault_recovered.to_owned());
            }
            self.sidebar.favourites.clone_from(&storage.data.favourites);
            self.sidebar.recent.clone_from(&storage.data.recent);
            self.sidebar.set_imported(&storage.data.imported);
            self.sidebar
                .set_netbox(&crate::netbox_source::listed(&storage.data.netboxes));
            self.sidebar.set_shared(&storage.data.shared);
            let mut storage = *storage;
            storage.data.note("vault opened");
            logging::prune(&storage);
            self.dirty = true;
            self.storage = Some(storage);
            if !std::mem::replace(&mut self.restored, true) {
                self.restore_layout();
            }
        }
        // Not before the first start is done: it decides what is read.
        if self.wizard.is_none() {
            self.start_waiting();
        }
        ui.ctx().request_repaint();
    }

    /// Start the tabs from the command line, which waited for the vault and
    /// the first start. What their host is, is only known now.
    fn start_waiting(&mut self) {
        for index in 0..self.tabs.len() {
            let tab = &self.tabs[index];
            // A restored tab waits for a click; Remote Desktop has its own.
            if tab.view.session.is_some() || tab.view.saved.dormant || tab.view.is_desktop() {
                continue;
            }
            let Some(target) = tab.target.clone() else {
                continue;
            };
            let tag = self.sidebar.tag_for(&target, &tab.view.saved.tag);
            let vendor = self.vendor_for(&target, &tab.view.saved.shown, &tag);
            let extras = self.extras_for(index);
            let tab = &mut self.tabs[index];
            tab.production |= sidebar::is_production(&tag);
            tab.view.saved.tag = tag;
            if vendor != tab.view.lines.vendor {
                tab.view.lines.vendor = vendor;
                tab.view.highlighter = Some(Highlighter::new(vendor));
            }
            tab.view.session = Some((self.connect)(&target, extras));
            // Without the vault there was none when the tab was opened.
            if let Some(storage) = &mut self.storage {
                match SessionLog::start(storage, &target.host, &tab.view.saved.tag) {
                    Some(Ok(log)) => tab.view.log = Some(log),
                    Some(Err(error)) => tab.view.status = error,
                    None => {}
                }
                self.dirty = true;
            }
        }
    }

    /// Write what changed to the vault.
    fn store(&mut self) {
        #[cfg(feature = "rdp")]
        if let Some(storage) = &mut self.storage {
            for view in self.tabs.iter_mut().map(|tab| &mut tab.view) {
                let Some(desktop) = &mut view.desktop else {
                    continue;
                };
                let (changed, password) = desktop.store(&mut storage.data);
                self.dirty |= changed;
                view.remember_passwords.extend(password);
            }
        }
        // Not on every step of a drag.
        let wanted = self.storage.is_some() && !self.panes.dragging;
        let layout = wanted.then(|| self.layout());
        let remember: String = self
            .tabs
            .iter_mut()
            .flat_map(|tab| tab.view.remember.drain(..))
            .collect();
        let passwords: Vec<StoredPassword> = self
            .tabs
            .iter_mut()
            .flat_map(|tab| tab.view.remember_passwords.drain(..))
            .collect();
        let Some(storage) = &mut self.storage else {
            return;
        };
        self.dirty |= !passwords.is_empty();
        for password in passwords {
            // The newer one replaces the older.
            let old = &mut storage.data.passwords;
            old.retain(|p| {
                p.hosts != password.hosts || p.user != password.user || p.port != password.port
            });
            old.push(password.clone());
            storage
                .data
                .note(format!("password stored for {}", password.hosts));
        }
        let mut changed = !remember.is_empty() || std::mem::take(&mut self.dirty);
        for line in remember.lines() {
            let host = line.split(' ').next().unwrap_or_default();
            storage.data.note(format!("host key remembered: {host}"));
        }
        storage.data.known_hosts.push_str(&remember);
        if let Some(layout) = layout
            && storage.data.layout != layout
        {
            storage.data.layout = layout;
            changed = true;
        }
        if !self.ask_profile {
            let profile = Some(self.prefs.profile.name().to_owned());
            changed |= storage.data.profile != profile;
            storage.data.profile = profile;
        }
        let appearance = Appearance::of(self.prefs);
        changed |= self.saved_appearance.as_ref() != Some(&appearance);
        if changed {
            let saved = storage.save(self.prefs);
            self.save_failed = saved.is_err();
            if let Err(error) = saved {
                self.notice = Some(describe(&error, self.prefs.texts()));
            }
            // Also after a failure: not again on every frame.
            self.saved_appearance = Some(appearance);
        }
    }

    /// The Tools menu.
    pub(crate) fn settings(&mut self, ui: &mut Ui) {
        let texts = self.prefs.texts();
        ui.scope(|ui| {
            if self.storage.is_some() && ui.button(texts.session_logs).clicked() {
                self.logs.open = true;
            }
            if self.storage.is_some() && ui.button(texts.commands).clicked() {
                self.commands.open = true;
            }
            if self.storage.is_some() && ui.button(texts.keys).clicked() {
                self.keys.open = true;
            }
            if self.storage.is_some() && ui.button(texts.profiles).clicked() {
                self.profiles.open = true;
            }
            if self.storage.is_some() && ui.button(texts.aliases).clicked() {
                self.aliases.open = true;
            }
            if self.storage.is_some() && ui.button(texts.import_hosts).clicked() {
                self.import.open = true;
            }
            if self.storage.is_some() && ui.button(texts.shared_list).clicked() {
                self.shared.open = true;
            }
            if self.storage.is_some() && ui.button("NetBox").clicked() {
                self.netbox.open = true;
            }
            if self.wipe.directory.is_some() && ui.button(texts.wizard_again).clicked() {
                // With the vault there already, its step is passed.
                let mut wizard = Wizard::only_hosts();
                wizard.sources.ssh_config = self.prefs.ssh_config;
                self.wizard = Some(wizard);
            }
            let mut read = self.prefs.ssh_config;
            if ui.checkbox(&mut read, texts.wizard_ssh_config).changed() {
                self.set_ssh_config(read);
                self.dirty = true;
            }
        });
    }

    fn profile_question(&mut self, ui: &Ui) {
        let texts = self.prefs.texts();
        dialog(ui, texts.profile_title, |ui| {
            ui.label(texts.profile_explain);
            ui.horizontal(|ui| {
                for profile in Profile::ALL {
                    if ui.button(profile.name()).clicked() {
                        self.prefs.profile = profile;
                        self.ask_profile = false;
                    }
                }
            });
        });
    }

    fn shortcuts(&mut self, ui: &Ui) {
        let keys = Modifiers::CTRL | Modifiers::SHIFT;
        if ui.input_mut(|i| i.consume_key(keys, Key::W)) {
            // An empty pane has no tab to close.
            if self.panes.focused_empty() {
                self.panes.close_pane(&mut self.active);
            } else {
                self.close(self.active);
            }
        }
        if !self.tabs.is_empty() {
            let count = self.tabs.len();
            if ui.input_mut(|i| i.consume_key(keys, Key::Tab)) {
                self.active = (self.active + count - 1) % count;
            } else if ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Tab)) {
                self.active = (self.active + 1) % count;
            }
        }
        let ended = self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.view.ended && tab.target.is_some());
        // Only when no text field wants the Enter.
        let free = !ui.ctx().text_edit_focused();
        if ended
            && free
            && !self.panes.focused_empty()
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
        {
            self.reconnect(self.active);
        }
    }

    pub(crate) fn tab_action(&mut self, action: TabAction) {
        match action {
            TabAction::Select(index) => {
                self.active = index;
                // Its pane gets the keyboard, also when it was in front already.
                self.panes.seen = None;
            }
            TabAction::Close(index) => self.close(index),
            TabAction::Move(index, pane) => {
                self.panes.move_tab(index, pane, &mut self.active);
            }
        }
    }

    /// One row of all tabs; split panes each have their own instead.
    fn tab_bar(&mut self, ui: &mut Ui) {
        let texts = self.prefs.texts();
        if self.panes.count() == 1 {
            let mut action = None;
            Panel::top("tabs").show_inside(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let all: Vec<usize> = (0..self.tabs.len()).collect();
                    let active = Some(self.active);
                    action = tab_row(ui, &mut self.tabs, &all, active, None, texts);
                });
            });
            if let Some(action) = action {
                self.tab_action(action);
            }
        }
        let production = self.production_shown();
        if !production.is_empty() {
            Panel::top("production").show_inside(ui, |ui| {
                let text = fill(texts.production, &[&production]);
                ui.label(
                    RichText::new(text)
                        .color(Color32::WHITE)
                        .background_color(PRODUCTION),
                );
            });
        }
    }
}

/// The tab on its way to another pane.
pub(crate) struct DraggedTab(pub usize);

/// What was clicked in a row of tabs.
pub(crate) enum TabAction {
    Select(usize),
    Close(usize),
    /// A tab to the pane with this number.
    Move(usize, usize),
}

/// The tabs `members`, of which `selected` is in front. `pane` is the number of
/// the pane the row is of, and how many there are.
pub(crate) fn tab_row(
    ui: &mut Ui,
    tabs: &mut [Tab],
    members: &[usize],
    selected: Option<usize>,
    pane: Option<(usize, usize)>,
    texts: &Texts,
) -> Option<TabAction> {
    let mut action = None;
    let several = tabs.len() > 1;
    for &index in members {
        let Some(tab) = tabs.get_mut(index) else {
            continue;
        };
        // A mark shows that a background tab needs an answer.
        let files = tab.view.files.as_ref().is_some_and(|f| f.asking());
        let asking = tab.view.question.is_some() || tab.view.screen_asking();
        let mark = if asking || files { "? " } else { "" };
        let tunnels = tab.view.tunnels.mark(texts);
        let mut title = RichText::new(format!("{mark}{}{tunnels}", tab.title));
        if tab.production {
            title = title.color(Color32::WHITE).background_color(PRODUCTION);
        }
        // A tab stays in one piece: a row that is too full ends before it.
        let font = egui::TextStyle::Button.resolve(ui.style());
        let name = ui
            .painter()
            .layout_no_wrap(title.text().to_owned(), font, Color32::PLACEHOLDER);
        let spacing = ui.spacing();
        let boxed = if several {
            spacing.icon_width + spacing.item_spacing.x
        } else {
            0.0
        };
        // The dot, the close button, the line after it and the room between.
        let rest = 9.0 + 4.0 * spacing.button_padding.x + 24.0 + 3.0 * spacing.item_spacing.x;
        let width = boxed + name.size().x + rest;
        let started = ui.cursor().left() > ui.max_rect().left() + 1.0;
        if started && ui.available_size_before_wrap().x < width {
            ui.end_row();
        }
        if several {
            multi::tick_box(ui, tab, texts);
        }
        icons::dot(ui, tab.view.session.is_some() && !tab.view.ended);
        let button = egui::Button::selectable(selected == Some(index), title);
        let response = ui.add(button.sense(egui::Sense::click_and_drag()));
        // With panes a tab can be dragged onto another one.
        if pane.is_some() {
            response.dnd_set_drag_payload(DraggedTab(index));
        }
        if response.clicked() {
            action = Some(TabAction::Select(index));
        }
        if let Some((own, count)) = pane {
            response.context_menu(|ui| {
                for other in (0..count).filter(|&n| n != own) {
                    let text = fill(texts.move_to_pane, &[&(other + 1).to_string()]);
                    if ui.button(text).clicked() {
                        action = Some(TabAction::Move(index, other));
                        ui.close();
                    }
                }
            });
        }
        if ui.small_button("x").on_hover_text(texts.close).clicked() {
            action = Some(TabAction::Close(index));
        }
        ui.separator();
    }
    action
}

pub(crate) fn title_of(target: &Target) -> String {
    match &target.user {
        Some(user) => format!("{user}@{}", target.host),
        None => target.host.clone(),
    }
}

/// The tag the configuration gives this target.
pub fn tag_of(environment: &Environment, target: &Target) -> String {
    settings_of(environment, target).tag.unwrap_or_default()
}

fn settings_of(environment: &Environment, target: &Target) -> Settings {
    let config = Config {
        file: environment.ssh_config_file(),
        context: Context {
            home: environment.home.clone(),
            local_user: environment.local_user.clone(),
        },
        exec: &|_| None,
    };
    // Of the host behind a screen destination, not of how it was written.
    let host = remote::host_of(&target.host).unwrap_or(&target.host);
    config.lookup(host, target.user.as_deref(), target.port)
}
