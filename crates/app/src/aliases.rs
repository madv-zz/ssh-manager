//! Command aliases that follow the device type: one way of typing for several
//! vendors. Off unless switched on. On Enter, a line that is exactly an alias
//! at a command prompt is erased on the device and the command for its type is
//! sent instead. When anything is uncertain, what was typed goes unchanged.

use egui::{Event, Modifiers};
use linesender::Vendor;
use serde::{Deserialize, Serialize};
use termscreen::Terminal;

use crate::input;
use crate::storage::Data;

/// Longest typed line that is followed.
const MAX_TYPED: usize = 256;
/// What the Backspace key sends.
const BACKSPACE: u8 = 0x7f;

/// One alias and the command it stands for per type of device; empty means:
/// send what was typed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Alias {
    pub name: String,
    pub huawei: String,
    pub h3c: String,
    pub cisco: String,
    pub juniper: String,
    pub linux: String,
}

impl Alias {
    fn new(name: &str, huawei: &str, h3c: &str, cisco: &str, juniper: &str) -> Self {
        Self {
            name: name.to_owned(),
            huawei: huawei.to_owned(),
            h3c: h3c.to_owned(),
            cisco: cisco.to_owned(),
            juniper: juniper.to_owned(),
            linux: String::new(),
        }
    }

    /// The command for this type of device, if it has one worth sending.
    pub fn command(&self, vendor: Vendor) -> Option<&str> {
        let command = match vendor {
            Vendor::Huawei => &self.huawei,
            Vendor::H3c => &self.h3c,
            Vendor::Cisco => &self.cisco,
            Vendor::Juniper => &self.juniper,
            Vendor::Linux => &self.linux,
            Vendor::Other => return None,
        };
        let usable =
            !command.is_empty() && *command != self.name && !command.chars().any(char::is_control);
        usable.then_some(command.as_str())
    }
}

/// The user's aliases, kept in the vault.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Aliases {
    pub on: bool,
    pub list: Vec<Alias>,
}

impl Default for Aliases {
    fn default() -> Self {
        Self {
            on: false,
            list: starter(),
        }
    }
}

impl Aliases {
    fn find(&self, name: &str) -> Option<&Alias> {
        self.list
            .iter()
            .find(|a| !a.name.is_empty() && a.name == name)
    }

    /// Put the starter set back. Other aliases stay.
    pub fn restore_starter(&mut self) {
        let mut list = starter();
        let own = |a: &Alias| !list.iter().any(|s| s.name == a.name);
        let own: Vec<Alias> = self.list.drain(..).filter(own).collect();
        list.extend(own);
        self.list = list;
    }
}

/// Only commands that show something: none may change a device.
pub fn starter() -> Vec<Alias> {
    let comware =
        |name, command, cisco, juniper| Alias::new(name, command, command, cisco, juniper);
    vec![
        comware(
            "sh ip route",
            "display ip routing-table",
            "show ip route",
            "show route",
        ),
        comware(
            "sh ip int br",
            "display ip interface brief",
            "show ip interface brief",
            "show interfaces terse",
        ),
        comware("sh ver", "display version", "show version", "show version"),
        comware(
            "sh run",
            "display current-configuration",
            "show running-config",
            "show configuration",
        ),
        comware(
            "sh int",
            "display interface",
            "show interfaces",
            "show interfaces",
        ),
        comware("sh arp", "display arp", "show arp", "show arp"),
    ]
}

/// What one view knows about the line being typed.
pub struct Typing {
    /// What was sent since the last Enter; `None` once a key was used whose
    /// effect on the line cannot be known here.
    typed: Option<String>,
    /// The device ended a line since the last Enter, so the screen is not
    /// showing the line before.
    answered: bool,
    /// The aliases of the open vault.
    aliases: Aliases,
    /// Other sessions get the same input.
    grouped: bool,
    /// What Enter sends instead, when the typed line is still this alias.
    enter: Option<(String, Vec<u8>)>,
}

impl Default for Typing {
    fn default() -> Self {
        Self {
            typed: Some(String::new()),
            answered: true,
            aliases: off(),
            grouped: false,
            enter: None,
        }
    }
}

fn off() -> Aliases {
    Aliases {
        on: false,
        list: Vec::new(),
    }
}

/// Follow what `bytes` do to the line on the device.
fn note(typed: &mut Option<String>, bytes: &[u8]) {
    for c in String::from_utf8_lossy(bytes).chars() {
        match c {
            // Enter, and Ctrl+C which drops the line.
            '\r' | '\x03' => *typed = Some(String::new()),
            '\x7f' => {
                if let Some(line) = typed {
                    line.pop();
                }
            }
            c if c.is_control() => *typed = None,
            c => match typed {
                Some(line) if line.len() < MAX_TYPED => line.push(c),
                _ => *typed = None,
            },
        }
    }
}

/// The screen shows a command prompt followed by exactly `tail`, with the
/// cursor at its end. Not at questions, pagers or in full-screen programs.
fn at_prompt(terminal: &Terminal, vendor: Vendor, tail: &str) -> bool {
    if terminal.alternate_screen() {
        return false;
    }
    let Some((column, row)) = terminal.cursor() else {
        return false;
    };
    let mut line = terminal.row_text(row);
    // Trailing spaces are not in the row text; a prompt may end in one.
    if !line.is_ascii() || line.len() > column || column - line.len() > 1 {
        return false;
    }
    while line.len() < column {
        line.push(' ');
    }
    let Some(prompt) = line.strip_suffix(tail) else {
        return false;
    };
    let bare = match vendor {
        Vendor::Juniper | Vendor::Linux => prompt.strip_suffix(' '),
        _ => Some(prompt),
    };
    bare.is_some_and(|bare| !bare.ends_with(' '))
        && vendor.is_prompt(prompt)
        && !vendor.is_question(&line)
}

/// What Enter should do in one session.
enum Verdict {
    AsTyped,
    Replace(Vec<u8>),
    /// There may be a command for this session, but it is not certain that it
    /// can safely take the place of what was typed.
    Unsafe,
}

impl Typing {
    /// Bytes that went to the device.
    pub(crate) fn sent(&mut self, bytes: &[u8]) {
        note(&mut self.typed, bytes);
        if bytes.contains(&b'\r') {
            self.answered = false;
            self.enter = None;
        }
    }

    /// Bytes that came from the device. What Enter was to do instead was
    /// decided on the screen before them, which may now ask something else.
    pub(crate) fn output(&mut self, bytes: &[u8]) {
        self.answered |= bytes.contains(&b'\n');
        self.enter = None;
    }

    /// Enter is decided for a whole group, so what arrives now waits for the
    /// next frame. Otherwise it could cancel the replacement for one receiver
    /// after another already got it.
    pub(crate) fn holds_output(&self) -> bool {
        self.grouped && self.enter.is_some()
    }

    /// A new connection, or none.
    pub(crate) fn reset(&mut self) {
        self.typed = Some(String::new());
        self.answered = true;
        self.enter = None;
    }

    /// The vault was locked.
    pub(crate) fn forget(&mut self) {
        self.aliases = off();
        self.enter = None;
    }

    /// The bytes for these key events, with an alias replaced at Enter.
    pub(crate) fn encode(&self, events: &[Event], held: Modifiers, cursor_keys: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut typed = self.typed.clone();
        for event in events {
            let mut bytes = input::to_bytes(std::slice::from_ref(event), held, cursor_keys);
            if bytes == b"\r"
                && let Some((name, instead)) = &self.enter
                && typed.as_ref() == Some(name)
            {
                bytes.clone_from(instead);
            }
            note(&mut typed, &bytes);
            out.extend(bytes);
        }
        out
    }

    /// A whole line about to be sent line by line. Nothing was typed on the
    /// device, so the command simply takes the place of the alias. Not while
    /// several sessions get the same input.
    pub(crate) fn line(&self, terminal: &Terminal, vendor: Vendor, bytes: Vec<u8>) -> Vec<u8> {
        if !self.aliases.on || self.grouped || !self.answered || self.typed.as_deref() != Some("") {
            return bytes;
        }
        let command = bytes
            .strip_suffix(b"\r")
            .and_then(|line| std::str::from_utf8(line).ok())
            .and_then(|line| self.aliases.find(line))
            .and_then(|alias| alias.command(vendor));
        match command {
            Some(command) if at_prompt(terminal, vendor, "") => format!("{command}\r").into_bytes(),
            _ => bytes,
        }
    }

    fn verdict(&self, terminal: &Terminal, vendor: Vendor, name: &str) -> Verdict {
        if self.typed.as_deref() != Some(name) {
            return Verdict::Unsafe;
        }
        let Some(command) = self.aliases.find(name).and_then(|a| a.command(vendor)) else {
            return Verdict::AsTyped;
        };
        if !self.answered || !at_prompt(terminal, vendor, name) {
            return Verdict::Unsafe;
        }
        let mut bytes = vec![BACKSPACE; name.chars().count()];
        bytes.extend_from_slice(command.as_bytes());
        bytes.push(b'\r');
        Verdict::Replace(bytes)
    }
}

/// Before the keys of this frame: hand the aliases to every tab, and work out
/// what Enter would do. With several receivers each is translated by its own
/// type, or none is.
pub(crate) fn prepare(data: Option<&Data>, tabs: &mut [crate::workspace::Tab], active: usize) {
    let none = off();
    let aliases = data.map_or(&none, |data| &data.aliases);
    let group = crate::multi::receivers(tabs);
    for (index, tab) in tabs.iter_mut().enumerate() {
        let typing = &mut tab.view.typing;
        if typing.aliases != *aliases {
            typing.aliases = aliases.clone();
        }
        typing.grouped = group.len() > 1 && group.contains(&index);
        typing.enter = None;
    }
    if !aliases.on {
        return;
    }
    let Some(lead) = tabs.get(active).filter(|t| crate::multi::live(&t.view)) else {
        return;
    };
    let Some(name) = lead.view.typing.typed.clone() else {
        return;
    };
    let which = if lead.view.typing.grouped {
        group
    } else {
        vec![active]
    };
    let mut replaced = Vec::new();
    for index in which {
        let view = &tabs[index].view;
        // Output still on its way could not be held against one receiver alone.
        let unread = view.session.as_ref().is_some_and(|s| !s.events.is_empty());
        if unread && view.typing.grouped {
            return;
        }
        match view
            .typing
            .verdict(&view.terminal, view.lines.vendor, &name)
        {
            Verdict::AsTyped => {}
            Verdict::Replace(bytes) => replaced.push((index, bytes)),
            Verdict::Unsafe => return,
        }
    }
    for (index, bytes) in replaced {
        tabs[index].view.typing.enter = Some((name.clone(), bytes));
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use tokio::sync::{mpsc, watch};

    use crate::session::{Event as FromSession, Session};
    use crate::window::View;

    #[test]
    fn output_waits_while_enter_is_decided_for_a_group() {
        let (events_in, events) = mpsc::channel(8);
        let (input, _typed) = mpsc::unbounded_channel();
        let (size, _) = watch::channel((80, 24));
        let mut view = View {
            session: Some(Session {
                events,
                input,
                size,
                breaks: None,
                files: None,
            }),
            ..View::default()
        };
        view.typing.grouped = true;
        view.typing.enter = Some(("sh ver".to_owned(), Vec::new()));
        let output = FromSession::Output(b"Password: ".to_vec());
        events_in.try_send(output).expect("room");
        let unread = |view: &View| !view.session.as_ref().expect("live").events.is_empty();
        let mut harness = Harness::new_ui_state(|ui, view: &mut View| view.ui(ui), view);
        assert!(unread(harness.state()), "held");
        harness.state_mut().typing.enter = None;
        harness.step();
        assert!(!unread(harness.state()), "read once nothing is decided");
    }
}
