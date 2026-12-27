//! What the program keeps: in the `data` directory beside the program, never
//! in the user's profile. Everything is in the vault; only language and theme
//! are readable, because the unlock screen needs them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use vault::Vault;
use zeroize::Zeroizing;

use crate::date;
use crate::prefs::{Language, Prefs, Profile, theme_from_name, theme_name};

const VAULT: &str = "vault";
const APPEARANCE: &str = "appearance.toml";

/// Beside the program, so that it travels with it on a USB drive.
pub fn data_directory() -> Option<PathBuf> {
    let program = std::env::current_exe().ok()?;
    Some(program.parent()?.join("data"))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub language: Option<String>,
    pub theme: Option<String>,
}

impl Appearance {
    pub fn of(prefs: Prefs) -> Self {
        Self {
            language: Some(prefs.language.code().to_owned()),
            theme: Some(theme_name(prefs.theme).to_owned()),
        }
    }

    pub fn apply(&self, prefs: &mut Prefs) {
        if let Some(code) = &self.language {
            prefs.language = Language::from_locale(code);
        }
        if let Some(theme) = &self.theme {
            prefs.theme = theme_from_name(theme);
        }
    }

    /// Nothing there, or unreadable, means no preference.
    pub fn read(directory: &Path) -> Self {
        fs::read_to_string(directory.join(APPEARANCE))
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }
}

/// A key pair that lives in the vault.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredKey {
    pub name: String,
    /// OpenSSH form, without passphrase.
    pub private: String,
    pub public: String,
    /// Host patterns this key is tried first for; empty: after the files of
    /// the SSH configuration.
    pub hosts: String,
}

/// Never show the private part.
impl std::fmt::Debug for StoredKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredKey")
            .field("name", &self.name)
            .field("hosts", &self.hosts)
            .finish_non_exhaustive()
    }
}

/// A password for the login prompt of the SSH protocol, nothing else.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredPassword {
    /// Host patterns; a password without one is never used.
    pub hosts: String,
    /// Empty: any user.
    pub user: String,
    pub password: String,
}

impl std::fmt::Debug for StoredPassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredPassword")
            .field("hosts", &self.hosts)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

/// Old algorithms for some hosts, for a reason, until a date.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Exception {
    pub hosts: String,
    pub reason: String,
    /// The last day it counts, `YYYY-MM-DD` in UTC.
    pub until: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// Seconds since 1970.
    pub at: u64,
    /// Never anything secret.
    pub what: String,
}

/// Older entries are dropped.
const MAX_LOG: usize = 10_000;
const MAX_RECENT: usize = 8;

/// The content of the vault.
#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    /// Chosen keys and mouse behaviour; absent until asked.
    pub profile: Option<String>,
    /// Host keys the user chose to remember, in `known_hosts` form.
    pub known_hosts: String,
    pub keys: Vec<StoredKey>,
    pub passwords: Vec<StoredPassword>,
    pub exceptions: Vec<Exception>,
    pub log: Vec<Entry>,
    pub favourites: Vec<String>,
    pub recent: Vec<String>,
}

impl Data {
    /// Add a line to the audit log.
    pub fn note(&mut self, what: impl Into<String>) {
        // One entry is one line in the export.
        let what = what.into().replace(char::is_control, " ");
        self.log.push(Entry {
            at: date::now(),
            what,
        });
        let extra = self.log.len().saturating_sub(MAX_LOG);
        self.log.drain(..extra);
    }

    /// Put a host in front of the recently used ones.
    pub fn used(&mut self, host: &str) {
        used(&mut self.recent, host);
    }

    pub fn profile(&self) -> Option<Profile> {
        let wanted = self.profile.as_deref()?;
        Profile::ALL.into_iter().find(|p| p.name() == wanted)
    }
}

#[derive(Debug)]
pub enum Error {
    Vault(vault::Error),
    Io(io::Error),
    /// The vault opened but its content cannot be read by this version.
    Content,
}

impl From<vault::Error> for Error {
    fn from(error: vault::Error) -> Self {
        Self::Vault(error)
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub fn used(recent: &mut Vec<String>, host: &str) {
    recent.retain(|name| name != host);
    recent.insert(0, host.to_owned());
    recent.truncate(MAX_RECENT);
}

pub struct Storage {
    directory: PathBuf,
    vault: Vault,
    pub data: Data,
}

impl Storage {
    pub fn exists(directory: &Path) -> bool {
        ["vault", "vault.new"]
            .iter()
            .any(|name| directory.join(name).exists())
    }

    pub fn create(directory: &Path, password: &str) -> Result<Self, Error> {
        fs::create_dir_all(directory)?;
        let vault = Vault::create(&directory.join(VAULT), password)?;
        Ok(Self {
            directory: directory.to_owned(),
            vault,
            data: Data::default(),
        })
    }

    pub fn open(directory: &Path, password: &str) -> Result<Self, Error> {
        let (vault, content) = Vault::open(&directory.join(VAULT), password)?;
        let text = std::str::from_utf8(&content).map_err(|_| Error::Content)?;
        // The error of the parser would quote the content.
        let data = toml::from_str(text).map_err(|_| Error::Content)?;
        Ok(Self {
            directory: directory.to_owned(),
            vault,
            data,
        })
    }

    pub fn change_password(&mut self, password: &str) -> Result<(), Error> {
        let content = Zeroizing::new(toml::to_string(&self.data).map_err(|_| Error::Content)?);
        self.vault.change_password(password, content.as_bytes())?;
        Ok(())
    }

    /// Write the audit log as text into the data directory, readable.
    pub fn export_log(&self) -> Result<PathBuf, Error> {
        let path = self.directory.join("audit-log.txt");
        let text: String = self
            .data
            .log
            .iter()
            .map(|entry| format!("{}\t{}\n", date::time(entry.at), entry.what))
            .collect();
        fs::write(&path, text)?;
        Ok(path)
    }

    pub fn recovered(&self) -> bool {
        self.vault.recovered()
    }

    pub fn save(&self, prefs: Prefs) -> Result<(), Error> {
        let content = Zeroizing::new(toml::to_string(&self.data).map_err(|_| Error::Content)?);
        self.vault.save(content.as_bytes())?;
        let appearance = toml::to_string(&Appearance::of(prefs)).map_err(|_| Error::Content)?;
        fs::write(self.directory.join(APPEARANCE), appearance)?;
        Ok(())
    }
}
