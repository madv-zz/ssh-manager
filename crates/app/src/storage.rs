//! What the program keeps: in the `data` directory beside the program, never
//! in the user's profile. Everything is in the vault; only language and theme
//! are readable, because the unlock screen needs them.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use vault::Vault;
use zeroize::{Zeroize, Zeroizing};

use crate::aliases::Aliases;
use crate::date;
use crate::imported::SavedHost;
use crate::netbox_source::NetboxData;
use crate::panes::SavedLayout;
use crate::prefs::{Language, Prefs, Profile, Scrollback, TextSize, theme_from_name, theme_name};
use crate::profiles::HostProfile;
use crate::shared_commands::SharedCommands;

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
    pub text_size: Option<String>,
    pub scrollback: Option<String>,
    /// Unset means the user was never asked.
    pub ssh_config: Option<bool>,
}

impl Appearance {
    pub fn of(prefs: Prefs) -> Self {
        Self {
            language: Some(prefs.language.code().to_owned()),
            theme: Some(theme_name(prefs.theme).to_owned()),
            text_size: Some(prefs.text_size.code().to_owned()),
            scrollback: Some(prefs.scrollback.code().to_owned()),
            ssh_config: prefs.set_up.then_some(prefs.ssh_config),
        }
    }

    pub fn apply(&self, prefs: &mut Prefs) {
        if let Some(code) = &self.language {
            prefs.language = Language::from_locale(code);
        }
        if let Some(theme) = &self.theme {
            prefs.theme = theme_from_name(theme);
        }
        if let Some(size) = &self.text_size {
            prefs.text_size = TextSize::from_code(size);
        }
        if let Some(lines) = &self.scrollback {
            prefs.scrollback = Scrollback::from_code(lines);
        }
        if let Some(read) = self.ssh_config {
            prefs.ssh_config = read;
            prefs.set_up = true;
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
    pub private: Secret,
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

/// A secret of the vault, wiped from memory when it is dropped, as locking
/// does.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl std::ops::Deref for Secret {
    type Target = String;

    fn deref(&self) -> &String {
        &self.0
    }
}

impl std::ops::DerefMut for Secret {
    fn deref_mut(&mut self) -> &mut String {
        &mut self.0
    }
}

impl From<String> for Secret {
    fn from(secret: String) -> Self {
        Self(secret)
    }
}

impl Zeroize for Secret {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.zeroize();
    }
}

/// Never show it.
impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

/// A password for the login prompt of the SSH protocol, or for Remote Desktop
/// when its hosts begin with `rdp://`; nothing else.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredPassword {
    /// Host patterns; a password without one is never used.
    pub hosts: String,
    /// Empty: any user.
    pub user: String,
    pub password: Secret,
    /// The port it was remembered for; it is not sent to another. None: typed
    /// in by hand, for any port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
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
    /// The old algorithms it is for. Empty: all the configuration names, or
    /// all when it names none, and telnet.
    pub algorithms: Vec<String>,
}

/// The certificate the user accepted for a Remote Desktop server.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Certificate {
    /// `host:port`.
    pub host: String,
    /// `SHA256:` and the digits.
    pub fingerprint: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// Seconds since 1970.
    pub at: u64,
    /// Never anything secret.
    pub what: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snippet {
    pub name: String,
    /// One or more lines, with fields written as `{{name}}`.
    pub text: String,
}

/// Older entries are dropped.
const MAX_LOG: usize = 10_000;
const MAX_RECENT: usize = 8;
const MIN_KEY_FILE: u64 = 32;
const MAX_KEY_FILE: u64 = 1024 * 1024;

/// A file the program made outside the data directory.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Made {
    /// Without links.
    pub path: String,
    /// Of the content as it was made: only that content is ever destroyed.
    pub sha256: String,
}

/// Make the data directory for its user only. One that is there is left as
/// its user set it.
fn private_directory(directory: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(directory)
}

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
    /// Hosts whose VNC server may be given a VNC password; nothing else.
    pub vnc_exceptions: Vec<Exception>,
    /// Hosts for which Remote Desktop may log in with NTLM.
    pub ntlm: Vec<Exception>,
    /// Remote Desktop certificates the user chose to remember.
    pub certificates: Vec<Certificate>,
    pub log: Vec<Entry>,
    pub favourites: Vec<String>,
    pub recent: Vec<String>,
    pub snippets: Vec<Snippet>,
    /// The hosts whose sessions are logged, as patterns; none by default.
    pub log_hosts: String,
    /// Days a log is kept; 0 means the default.
    pub log_days: u32,
    /// The key of the logs, in hexadecimal.
    pub log_key: Secret,
    /// Hosts taken over from another program.
    pub imported: Vec<SavedHost>,
    /// What was accepted and rejected of each shared list.
    pub shared: Vec<SharedList>,
    /// Per NetBox server: address, token, folder and the accepted list.
    pub netboxes: Vec<NetboxData>,
    /// The one server of an older vault; moved to `netboxes` when opened.
    #[serde(rename = "netbox", skip_serializing)]
    pub single_netbox: Option<NetboxData>,
    /// The accepted commands of a shared file.
    pub shared_commands: SharedCommands,
    /// The open tabs and panes, restored without connecting.
    pub layout: SavedLayout,
    /// Backups and key files the program made, so that "Wipe all" can name
    /// them.
    pub backups: Vec<Made>,
    pub key_files: Vec<Made>,
    /// Defaults for groups of hosts, in the user's order.
    pub profiles: Vec<HostProfile>,
    /// Command aliases per device type, and whether they are on.
    pub aliases: Aliases,
}

/// One shared list: where it is and what the user decided about it.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SharedList {
    pub path: String,
    /// Where the host list shows its hosts, above the folders of the list
    /// itself; empty: those folders alone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    /// `sync::State` as TOML.
    pub state: String,
    /// For a list on a web server that asks for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<Secret>,
}

impl std::fmt::Debug for SharedList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedList")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Data {
    /// Bring what an older version stored to its present place.
    fn upgrade(&mut self) {
        if let Some(netbox) = self.single_netbox.take()
            && !netbox.address.is_empty()
        {
            self.netboxes.insert(0, netbox);
        }
    }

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
    /// The key file cannot be read, or is too small or too large.
    KeyFile,
    /// A key file beside the vault would be no second factor.
    SameDrive,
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

/// Whether two places are on one drive; unknown counts as the same.
pub fn same_drive(a: &Path, b: &Path) -> bool {
    let (Ok(a), Ok(b)) = (nearest(a), nearest(b)) else {
        return true;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::metadata(a), fs::metadata(b)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev(),
            _ => true,
        }
    }
    #[cfg(not(unix))]
    {
        a.components().next() == b.components().next()
    }
}

/// The path itself, or the closest directory above it that exists.
fn nearest(path: &Path) -> io::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    path.ancestors()
        .find_map(|p| fs::canonicalize(p).ok())
        .ok_or_else(|| io::ErrorKind::NotFound.into())
}

fn read_key_file(path: &Path, vault_directory: &Path) -> Result<Zeroizing<Vec<u8>>, Error> {
    let file = fs::File::open(path).map_err(|_| Error::KeyFile)?;
    if same_drive(path, vault_directory) {
        return Err(Error::SameDrive);
    }
    let mut content = Zeroizing::new(Vec::new());
    file.take(MAX_KEY_FILE + 1)
        .read_to_end(&mut content)
        .map_err(|_| Error::KeyFile)?;
    if !(MIN_KEY_FILE..=MAX_KEY_FILE).contains(&(content.len() as u64)) {
        return Err(Error::KeyFile);
    }
    Ok(content)
}

/// Remember a file that was just made.
fn made(list: &mut Vec<Made>, path: &Path, content: &[u8]) {
    let Ok(path) = fs::canonicalize(path) else {
        return;
    };
    if let Some(path) = path.to_str() {
        list.retain(|known| known.path != path);
        list.push(Made {
            path: path.to_owned(),
            sha256: vault::sha256_hex(content),
        });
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

/// The audit log as text.
pub(crate) fn log_text(data: &Data) -> String {
    let mut text = sessionlog::EXPORT_HEADER.to_owned();
    for entry in &data.log {
        text.push_str(&format!("{}\t{}\n", date::time(entry.at), entry.what));
    }
    text
}

impl Storage {
    pub fn exists(directory: &Path) -> bool {
        ["vault", "vault.new"]
            .iter()
            .any(|name| directory.join(name).exists())
    }

    pub fn create(directory: &Path, password: &str) -> Result<Self, Error> {
        private_directory(directory)?;
        let vault = Vault::create(&directory.join(VAULT), password)?;
        Ok(Self {
            directory: directory.to_owned(),
            vault,
            // A new vault logs every session; the person can narrow that.
            data: Data {
                log_hosts: "*".to_owned(),
                ..Data::default()
            },
        })
    }

    pub fn open(directory: &Path, password: &str) -> Result<Self, Error> {
        Self::open_with(directory, password, None)
    }

    pub fn open_with(
        directory: &Path,
        password: &str,
        key_file: Option<&Path>,
    ) -> Result<Self, Error> {
        let file = key_file
            .map(|path| read_key_file(path, directory))
            .transpose()?;
        let (vault, content) = Vault::open_with(
            &directory.join(VAULT),
            password,
            file.as_ref().map(|f| f.as_slice()),
        )?;
        let text = std::str::from_utf8(&content).map_err(|_| Error::Content)?;
        // The error of the parser would quote the content.
        let mut data: Data = toml::from_str(text).map_err(|_| Error::Content)?;
        data.upgrade();
        Ok(Self {
            directory: directory.to_owned(),
            vault,
            data,
        })
    }

    pub fn wants_key_file(directory: &Path) -> bool {
        vault::wants_key_file(&directory.join(VAULT))
    }

    fn content(&self) -> Result<Zeroizing<String>, Error> {
        Ok(Zeroizing::new(
            toml::to_string(&self.data).map_err(|_| Error::Content)?,
        ))
    }

    /// A vault with a key file keeps asking for one: give it again, or say
    /// with `drop_key_file` that it has to go.
    pub fn change_password(
        &mut self,
        current: &str,
        password: &str,
        key_file: Option<&Path>,
        drop_key_file: bool,
    ) -> Result<Option<Zeroizing<String>>, Error> {
        if key_file.is_none() && self.vault.uses_key_file() && !drop_key_file {
            return Err(Error::Vault(vault::Error::KeyFileNeeded));
        }
        let file = key_file
            .map(|path| read_key_file(path, &self.directory))
            .transpose()?;
        let content = self.content()?;
        Ok(self.vault.change_password(
            current,
            password,
            file.as_ref().map(|f| f.as_slice()),
            content.as_bytes(),
        )?)
    }

    pub fn uses_key_file(&self) -> bool {
        self.vault.uses_key_file()
    }

    /// A new recovery code; show it once.
    pub fn new_recovery_code(&mut self, password: &str) -> Result<Zeroizing<String>, Error> {
        let content = self.content()?;
        Ok(self.vault.new_recovery_code(password, content.as_bytes())?)
    }

    /// Make a new key file; an existing file is left alone.
    pub fn make_key_file(&mut self, path: &Path) -> Result<(), Error> {
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
        if same_drive(parent.unwrap_or(Path::new(".")), &self.directory) {
            return Err(Error::SameDrive);
        }
        let content = vault::new_key_file()?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(path)?;
        file.write_all(content.as_ref())?;
        file.sync_all()?;
        made(&mut self.data.key_files, path, content.as_ref());
        Ok(())
    }

    /// Copy the vault, which is encrypted as it is. Nothing is overwritten.
    pub fn backup(&mut self, to: &Path) -> Result<(), Error> {
        self.vault.backup(to)?;
        if let Ok(content) = fs::read(to) {
            made(&mut self.data.backups, to, &content);
        }
        Ok(())
    }

    /// Put a backup in place of the vault, after it opened with this password.
    pub fn restore(
        directory: &Path,
        from: &Path,
        password: &str,
        key_file: Option<&Path>,
    ) -> Result<(), Error> {
        let file = key_file
            .map(|path| read_key_file(path, directory))
            .transpose()?;
        fs::create_dir_all(directory)?;
        let file = file.as_ref().map(|f| f.as_slice());
        Ok(vault::restore(
            &directory.join(VAULT),
            from,
            password,
            file,
        )?)
    }

    /// Write the audit log as text into the data directory, readable by its
    /// user only. What is there is removed first, so that a link is not
    /// followed.
    pub fn export_log(&self) -> Result<PathBuf, Error> {
        let path = self.directory.join("audit-log.txt");
        match fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options
            .open(&path)?
            .write_all(log_text(&self.data).as_bytes())?;
        Ok(path)
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn recovered(&self) -> bool {
        self.vault.recovered()
    }

    /// Let go of the vault while its last changes could not be saved.
    pub fn into_unsaved(self) -> Result<vault::Unsaved, Error> {
        let content = self.content()?;
        Ok(self.vault.into_unsaved(content.as_bytes())?)
    }

    pub fn save(&self, prefs: Prefs) -> Result<(), Error> {
        let content = Zeroizing::new(toml::to_string(&self.data).map_err(|_| Error::Content)?);
        self.vault.save(content.as_bytes())?;
        let appearance = toml::to_string(&Appearance::of(prefs)).map_err(|_| Error::Content)?;
        fs::write(self.directory.join(APPEARANCE), appearance)?;
        Ok(())
    }
}

#[cfg(test)]
mod upgrade_tests {
    use super::*;

    #[test]
    fn the_one_netbox_of_an_older_vault_is_kept() {
        let old = "[netbox]\naddress = \"https://netbox.example.com\"\n";
        let mut data: Data = toml::from_str(old).expect("reads");
        data.upgrade();
        assert_eq!(data.netboxes.len(), 1);
        assert_eq!(data.netboxes[0].address, "https://netbox.example.com");
        let written = toml::to_string(&data).expect("writes");
        let again: Data = toml::from_str(&written).expect("reads");
        assert!(again.single_netbox.is_none());
        assert_eq!(again.netboxes.len(), 1);
    }
}
