//! NetBox as a source of hosts: what the vault keeps of it, fetching on a
//! thread of its own, and the accepted hosts as the host list shows them.
//!
//! The API token lives only in the vault. It is never put in an error, the
//! audit log or a readable file.

use std::fs;
use std::io::Read;
use std::path::Path;

use netbox::{Client, Error, Inventory};
use serde::{Deserialize, Serialize};
use sync::{Host, State};
use zeroize::{Zeroize, Zeroizing};

use crate::cli::{Listed, Target};
use crate::netbox_select::Selection;
use crate::sidebar::{HostEntry, is_production};

/// The most read of a file with CA certificates.
const MAX_CA: u64 = 1024 * 1024;

/// The connection and the accepted list, as the vault keeps them.
#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetboxData {
    /// Empty: not set up.
    pub address: String,
    /// Where the host list shows its hosts; empty: "netbox".
    pub folder: String,
    /// A file with certificates to trust besides those of the system.
    pub ca_file: String,
    pub token: Token,
    /// What was accepted and rejected, as [`State::to_toml`] writes it.
    pub state: String,
    /// What of NetBox is imported.
    pub selection: Selection,
}

/// Per server its folder and accepted hosts, as the host list takes them.
pub fn listed(sources: &[NetboxData]) -> Vec<(&str, Vec<Host>)> {
    sources.iter().map(|s| (s.folder(), s.hosts())).collect()
}

/// Never show the token.
impl std::fmt::Debug for NetboxData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetboxData")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

/// The API token, wiped when dropped.
#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Token(pub String);

impl Drop for Token {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl NetboxData {
    /// The folder of its hosts in the host list.
    pub fn folder(&self) -> &str {
        if self.folder.is_empty() {
            "netbox"
        } else {
            &self.folder
        }
    }

    /// `None` when what is stored cannot be read; it is then left alone.
    pub fn accepted(&self) -> Option<State> {
        State::from_toml(&self.state).ok()
    }

    /// The accepted hosts, for the list. Works without a network.
    pub fn hosts(&self) -> Vec<Host> {
        self.accepted()
            .map(|state| state.hosts().cloned().collect())
            .unwrap_or_default()
    }
}

/// Why nothing was fetched.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The file with CA certificates cannot be read.
    CaFile,
    NetBox(Error),
}

/// Make a client from what is stored. No connection is made and no file read.
pub fn client(data: &NetboxData) -> Result<Client, Failure> {
    Client::new(&data.address, &data.token.0).map_err(Failure::NetBox)
}

/// Connect and read everything. Blocks: not for the thread of the window.
pub fn fetch(mut client: Client, ca_file: &str) -> Result<Inventory, Failure> {
    if !ca_file.is_empty() {
        let pem = read_ca(Path::new(ca_file)).ok_or(Failure::CaFile)?;
        client = client.with_ca(&pem).map_err(|_| Failure::CaFile)?;
    }
    client.fetch_inventory().map_err(Failure::NetBox)
}

/// Only an ordinary file: reading a pipe or device would not end.
fn read_ca(path: &Path) -> Option<Zeroizing<Vec<u8>>> {
    if !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut pem = Zeroizing::new(Vec::new());
    fs::File::open(path)
        .ok()?
        .take(MAX_CA + 1)
        .read_to_end(&mut pem)
        .ok()?;
    (pem.len() as u64 <= MAX_CA).then_some(pem)
}

/// The one tag of the list: the one that marks production if there is one.
fn tag(host: &Host) -> String {
    host.tags
        .iter()
        .find(|tag| is_production(tag))
        .or_else(|| host.tags.first())
        .cloned()
        .unwrap_or_default()
}

/// A host as the list shows it, and where a click on it goes.
pub fn entry(host: &Host) -> (HostEntry, Target) {
    let entry = HostEntry {
        name: host.name.clone(),
        address: host.address.clone(),
        folder: "netbox".to_owned(),
        tag: tag(host),
        site: host.site.clone().unwrap_or_default(),
        sub: String::new(),
    };
    let target = Target {
        host: host.address.clone(),
        user: host.user.clone(),
        port: (host.port != 22).then_some(host.port),
        key: None,
        listed: Some(Listed {
            jump: host.jump.clone(),
            allow_old: host.allow_old.clone(),
        }),
    };
    (entry, target)
}
