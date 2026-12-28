//! Hosts taken over from another program: reading its files and deciding what
//! is kept. Nothing from a file is run or opened; a key path is only shown and
//! stored as text.
//!
//! The files may be hostile. What is read is limited in size and number, and
//! links inside a chosen folder are not followed.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::Read;
use std::path::Path;

use import::hostkeys::{self, HostKey, HostKeys};
use import::{
    Dropped, Import, MAX_FILE, MAX_SESSIONS, Session, Skipped, Target, mobaxterm, putty, xshell,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::console_session;

/// Hosts the vault keeps from imports, so that it stays openable.
pub const MAX_SAVED: usize = 10_000;
/// Folders below the chosen one.
const MAX_DEPTH: usize = 8;
/// Files and folders looked at in a chosen folder.
const MAX_ENTRIES: usize = 10_000;
/// Bytes read from all files of a chosen folder together.
const MAX_TOTAL: usize = 32 * 1024 * 1024;

/// An imported host as the vault keeps it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedHost {
    pub name: String,
    pub folder: String,
    /// What goes where a host name goes: a name or address, `telnet://…` or
    /// `serial:…`.
    pub address: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    /// The key as the other program wrote it. Never opened from here.
    pub key: String,
}

impl SavedHost {
    fn same_place(&self, other: &Self) -> bool {
        (&self.address, &self.user, self.port) == (&other.address, &other.user, other.port)
    }
}

/// Why nothing at all could be read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Unreadable,
    TooLarge,
    TooMany,
    UnknownFormat,
    /// An `.xts` file is a zip, which is not unpacked here.
    Zipped,
    /// No sessions or host keys of `PuTTY` on this computer.
    NoPutty,
}

/// Why one entry is not taken over.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Why {
    Unsupported,
    Invalid,
    NameTaken,
    Full,
    UnknownFormat,
    TooLarge,
    Unreadable,
    Link,
    TooDeep,
}

/// What the files hold.
#[derive(Debug, Default)]
pub struct Found {
    pub sessions: Vec<Session>,
    pub skipped: Vec<(String, Why)>,
    /// Keys `PuTTY` had accepted; nothing is trusted by finding them.
    pub host_keys: Vec<HostKey>,
}

impl Found {
    pub(crate) fn take(&mut self, import: Import) -> Result<(), Failure> {
        self.sessions.extend(import.sessions);
        self.take_skipped(import.skipped)
    }

    pub(crate) fn take_keys(&mut self, found: HostKeys) -> Result<(), Failure> {
        self.host_keys.extend(found.keys);
        self.take_skipped(found.skipped)
    }

    fn take_skipped(&mut self, entries: Vec<Skipped>) -> Result<(), Failure> {
        for skipped in entries {
            let why = match skipped.reason {
                import::Reason::Unsupported => Why::Unsupported,
                import::Reason::Invalid => Why::Invalid,
            };
            self.skipped.push((skipped.name, why));
        }
        self.check()
    }

    fn skip(&mut self, name: &str, why: Why) -> Result<(), Failure> {
        self.skipped.push((shown(name), why));
        self.check()
    }

    fn check(&self) -> Result<(), Failure> {
        if self.sessions.len() + self.skipped.len() > MAX_SESSIONS
            || self.host_keys.len() > MAX_SESSIONS
        {
            return Err(Failure::TooMany);
        }
        Ok(())
    }
}

/// A file name for on screen.
fn shown(name: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    name.chars().filter(|&c| !hidden(c)).take(200).collect()
}

/// Read one export file, or a folder with a file per session.
pub fn read(path: &Path) -> Result<Found, Failure> {
    let metadata = fs::metadata(path).map_err(|_| Failure::Unreadable)?;
    let mut found = Found::default();
    if metadata.is_dir() {
        folder(path, &mut found)?;
    } else {
        let bytes = contents(path)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        parse(&name, &name, &bytes)?.add_to(&mut found)?;
    }
    Ok(found)
}

/// At most one byte more than the parsers take, so that they see it is too
/// large. Only ordinary files: reading a pipe or device would not end.
fn contents(path: &Path) -> Result<Zeroizing<Vec<u8>>, Failure> {
    let metadata = fs::metadata(path).map_err(|_| Failure::Unreadable)?;
    if !metadata.is_file() {
        return Err(Failure::Unreadable);
    }
    if metadata.len() > MAX_FILE as u64 {
        return Err(Failure::TooLarge);
    }
    let file = fs::File::open(path).map_err(|_| Failure::Unreadable)?;
    // Exports can hold stored passwords of the other program: the buffer is
    // wiped, and sized at once so that no copies are left behind.
    let size = usize::try_from(metadata.len()).map_err(|_| Failure::TooLarge)?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(size + 2));
    file.take(MAX_FILE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Unreadable)?;
    if bytes.len() > MAX_FILE {
        return Err(Failure::TooLarge);
    }
    Ok(bytes)
}

/// The kind of file follows from its name. `below` is the path below the chosen
/// folder, which gives an Xshell session its folder.
fn parse(name: &str, below: &str, bytes: &[u8]) -> Result<Parsed, Failure> {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    if name == "sshhostkeys" {
        return Ok(Parsed {
            sessions: Import::default(),
            keys: hostkeys::file(bytes).map_err(failure)?,
        });
    }
    let mut keys = HostKeys::default();
    let parsed = match extension.as_deref() {
        Some("reg") => {
            keys = hostkeys::reg(bytes).map_err(failure)?;
            putty::reg(bytes)
        }
        Some("mxtsessions" | "ini") => mobaxterm::mxtsessions(bytes),
        Some("xsh") => xshell::xsh(below, bytes),
        Some("xts") => return Err(Failure::Zipped),
        _ => putty::session_file(name, bytes),
    };
    Ok(Parsed {
        sessions: parsed.map_err(failure)?,
        keys,
    })
}

/// What one file holds.
struct Parsed {
    sessions: Import,
    keys: HostKeys,
}

impl Parsed {
    fn add_to(self, found: &mut Found) -> Result<(), Failure> {
        found.take(self.sessions)?;
        found.take_keys(self.keys)
    }
}

fn failure(error: import::Error) -> Failure {
    match error {
        import::Error::TooLarge => Failure::TooLarge,
        import::Error::TooManySessions => Failure::TooMany,
        import::Error::NotThisFormat => Failure::UnknownFormat,
    }
}

fn folder(root: &Path, found: &mut Found) -> Result<(), Failure> {
    // In order of name, so that the same folder gives the same names again.
    let mut waiting = VecDeque::from([(root.to_path_buf(), String::new(), 0)]);
    let (mut entries, mut total) = (0, 0);
    while let Some((directory, prefix, depth)) = waiting.pop_front() {
        let Ok(listing) = fs::read_dir(&directory) else {
            if depth == 0 {
                return Err(Failure::Unreadable);
            }
            found.skip(&prefix, Why::Unreadable)?;
            continue;
        };
        let mut names = Vec::new();
        for entry in listing {
            entries += 1;
            if entries > MAX_ENTRIES {
                return Err(Failure::TooMany);
            }
            let Ok(entry) = entry else { continue };
            names.push(entry.file_name());
        }
        names.sort();
        for name in names {
            let path = directory.join(&name);
            let name = name.to_string_lossy();
            let below = format!("{prefix}{name}");
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                found.skip(&below, Why::Unreadable)?;
                continue;
            };
            if metadata.is_symlink() {
                found.skip(&below, Why::Link)?;
            } else if metadata.is_dir() {
                if depth < MAX_DEPTH {
                    waiting.push_back((path, format!("{below}/"), depth + 1));
                } else {
                    found.skip(&below, Why::TooDeep)?;
                }
            } else {
                let parsed = contents(&path).and_then(|bytes| {
                    total += bytes.len();
                    if total > MAX_TOTAL {
                        return Err(Failure::TooMany);
                    }
                    parse(&name, &below, &bytes)
                });
                match parsed {
                    Ok(parsed) => parsed.add_to(found)?,
                    Err(Failure::TooMany) => return Err(Failure::TooMany),
                    Err(Failure::TooLarge) => found.skip(&below, Why::TooLarge)?,
                    Err(Failure::Unreadable) => found.skip(&below, Why::Unreadable)?,
                    Err(Failure::UnknownFormat | Failure::Zipped | Failure::NoPutty) => {
                        found.skip(&below, Why::UnknownFormat)?;
                    }
                }
            }
        }
    }
    Ok(())
}

/// One host that would be stored, and the settings it loses.
#[derive(Debug, PartialEq)]
pub struct Planned {
    pub host: SavedHost,
    pub dropped: Vec<Dropped>,
}

/// What an import would do; shown before anything is stored.
#[derive(Debug, Default)]
pub struct Preview {
    pub hosts: Vec<Planned>,
    pub skipped: Vec<(String, Why)>,
}

/// `known` are the names in use outside the imports, `saved` the imports so
/// far. No name is used twice.
pub fn preview<'a>(
    found: Found,
    known: impl Iterator<Item = &'a str>,
    saved: &[SavedHost],
) -> Preview {
    let mut taken: HashMap<String, Option<SavedHost>> =
        known.map(|name| (name.to_owned(), None)).collect();
    taken.extend(saved.iter().map(|h| (h.name.clone(), Some(h.clone()))));
    let room = MAX_SAVED.saturating_sub(saved.len());
    let mut preview = Preview {
        hosts: Vec::new(),
        skipped: found.skipped,
    };
    for session in found.sessions {
        let dropped = session.dropped.clone();
        let name = session.name.clone();
        let Some(mut host) = convert(session) else {
            preview.skipped.push((name, Why::Invalid));
            continue;
        };
        if let Some(there) = taken.get(&host.name) {
            // Two folders often have a host of the same name. The same place
            // under the same name is an earlier import of this one.
            let longer = format!("{}/{}", host.folder, host.name);
            let other = !there.as_ref().is_some_and(|t| t.same_place(&host));
            if other && !host.folder.is_empty() && !taken.contains_key(&longer) {
                host.name = longer;
            } else {
                preview.skipped.push((host.name, Why::NameTaken));
                continue;
            }
        }
        if preview.hosts.len() >= room {
            preview.skipped.push((host.name, Why::Full));
            continue;
        }
        taken.insert(host.name.clone(), Some(host.clone()));
        preview.hosts.push(Planned { host, dropped });
    }
    preview
}

/// `None` for a host name that the program would read as something else.
fn convert(session: Session) -> Option<SavedHost> {
    let plain = |host: &str| {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let lower = host.to_ascii_lowercase();
        let special = lower.starts_with("serial:") || lower.starts_with("telnet:");
        (!host.is_empty() && !host.starts_with('-') && !special).then(|| host.to_owned())
    };
    let (address, user, port) = match session.target {
        Target::Ssh { host, port } => {
            // A colon would be a password written into the user field.
            if session.user.as_ref().is_some_and(|u| u.contains(':')) {
                return None;
            }
            (plain(&host)?, session.user, port)
        }
        Target::Telnet { host, port } => {
            let host = plain(&host)?;
            let host = if host.contains(':') {
                format!("[{host}]")
            } else {
                host
            };
            let port = port.map_or_else(String::new, |p| format!(":{p}"));
            (format!("telnet://{host}{port}"), None, None)
        }
        Target::Serial { line, baud } => {
            let speed = baud.map_or_else(String::new, |b| format!("@{b}"));
            (format!("serial:{line}{speed}"), None, None)
        }
    };
    if (address.starts_with("telnet://") || address.starts_with("serial:"))
        && console_session::address(&address).is_none()
    {
        return None;
    }
    let name = if session.name.is_empty() {
        address.clone()
    } else {
        session.name
    };
    Some(SavedHost {
        name,
        folder: session.folder,
        address,
        user,
        port,
        key: session.key.unwrap_or_default(),
    })
}
