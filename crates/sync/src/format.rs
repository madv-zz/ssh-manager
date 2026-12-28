//! The list format (TOML, version 1) and what a value may look like.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Error;

/// The largest list file.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
/// The most hosts in one list.
pub const MAX_HOSTS: usize = 10_000;
const VERSION: u32 = 1;
const MAX_TAGS: usize = 32;
const MAX_ALGORITHMS: usize = 16;
const MAX_ADMINISTRATORS: usize = 256;

/// One host in a shared list.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Host {
    /// Stays the same when the host is renamed or moved. Unique in its list.
    pub id: String,
    pub name: String,
    /// Host name or IP address, without port.
    pub address: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// As `ProxyJump`: `[user@]host[:port]`, a chain separated by commas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<String>,
    /// Old algorithms this host needs on top of the strict set, by SSH name.
    /// Anything listed here makes the connection weaker.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_old: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    /// What the host does, such as its device role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// The group of the site, as `NetBox` has them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_group: Option<String>,
    /// Who made the device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

fn default_port() -> u16 {
    22
}

/// Who may publish. With a plain file this is a request to the program, not a
/// lock: whoever can write the file can change it with any editor.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Access {
    #[default]
    Everyone,
    /// The user names of the administrators.
    Administrators(Vec<String>),
}

impl Access {
    /// Whether the program lets `user` publish. Case does not matter.
    pub fn allows(&self, user: &str) -> bool {
        match self {
            Access::Everyone => true,
            Access::Administrators(names) => names
                .iter()
                .any(|name| name.to_lowercase() == user.to_lowercase()),
        }
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Publishers {
    #[default]
    Everyone,
    Administrators,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    #[serde(default)]
    publish: Publishers,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    administrators: Vec<String>,
    #[serde(default, rename = "host", skip_serializing_if = "Vec::is_empty")]
    hosts: Vec<Host>,
}

/// A checked list, as any source delivers it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct List {
    access: Access,
    hosts: BTreeMap<String, Host>,
}

impl List {
    /// Checks every value and that no id is used twice.
    pub fn new(access: Access, hosts: Vec<Host>) -> Result<Self, Error> {
        if let Access::Administrators(names) = &access {
            let ok = !names.is_empty()
                && names.len() <= MAX_ADMINISTRATORS
                && names.iter().all(|name| is_label(name));
            if !ok {
                return Err(Error::Invalid {
                    host: None,
                    field: "administrators",
                });
            }
        }
        Ok(Self {
            access,
            hosts: by_id(hosts, MAX_HOSTS)?,
        })
    }

    pub fn access(&self) -> &Access {
        &self.access
    }

    /// The hosts in the order of their ids.
    pub fn hosts(&self) -> impl Iterator<Item = &Host> {
        self.hosts.values()
    }

    pub fn get(&self, id: &str) -> Option<&Host> {
        self.hosts.get(id)
    }

    pub fn from_toml(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_BYTES {
            return Err(Error::TooLarge);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| Error::Syntax(None))?;
        // The version first: a newer format may have fields we do not know.
        #[derive(Deserialize)]
        struct Version {
            version: u32,
        }
        let Version { version } = parse(text)?;
        if version > VERSION {
            return Err(Error::Newer);
        }
        if version != VERSION {
            return Err(Error::Syntax(None));
        }
        let document: Document = parse(text)?;
        let access = match document.publish {
            Publishers::Everyone => Access::Everyone,
            Publishers::Administrators => Access::Administrators(document.administrators),
        };
        Self::new(access, document.hosts)
    }

    pub fn to_toml(&self) -> Result<String, Error> {
        let (publish, administrators) = match &self.access {
            Access::Everyone => (Publishers::Everyone, Vec::new()),
            Access::Administrators(names) => (Publishers::Administrators, names.clone()),
        };
        let text = toml::to_string(&Document {
            version: VERSION,
            publish,
            administrators,
            hosts: self.hosts.values().cloned().collect(),
        })
        .map_err(|_| Error::Syntax(None))?;
        if text.len() > MAX_BYTES {
            return Err(Error::TooLarge);
        }
        Ok(text)
    }
}

/// Parse without repeating the input in the error.
pub(crate) fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, Error> {
    toml::from_str(text).map_err(|error| {
        let line = error
            .span()
            .and_then(|span| text.as_bytes().get(..span.start))
            .map(|before| 1 + before.iter().filter(|&&b| b == b'\n').count());
        Error::Syntax(line)
    })
}

pub(crate) fn by_id(hosts: Vec<Host>, max: usize) -> Result<BTreeMap<String, Host>, Error> {
    if hosts.len() > max {
        return Err(Error::TooLarge);
    }
    let mut map = BTreeMap::new();
    for host in hosts {
        check(&host)?;
        let id = host.id.clone();
        if map.insert(id.clone(), host).is_some() {
            return Err(Error::Invalid {
                host: Some(id),
                field: "a second host with this id",
            });
        }
    }
    Ok(map)
}

pub(crate) fn check(host: &Host) -> Result<(), Error> {
    if !id(&host.id) {
        // The id itself is not repeated: it may be anything.
        return Err(Error::Invalid {
            host: None,
            field: "id",
        });
    }
    let field = if !is_label(&host.name) {
        "name"
    } else if !address(&host.address) {
        "address"
    } else if host.port == 0 {
        "port"
    } else if !host.user.as_deref().is_none_or(user) {
        "user"
    } else if !host.jump.as_deref().is_none_or(jump) {
        "jump"
    } else if host.allow_old.len() > MAX_ALGORITHMS || !host.allow_old.iter().all(|a| algorithm(a))
    {
        "allow_old"
    } else if !host.folder.as_deref().is_none_or(is_label) {
        "folder"
    } else if !host.site.as_deref().is_none_or(is_label) {
        "site"
    } else if !host.region.as_deref().is_none_or(is_label) {
        "region"
    } else if !host.role.as_deref().is_none_or(is_label) {
        "role"
    } else if !host.site_group.as_deref().is_none_or(is_label) {
        "site_group"
    } else if !host.manufacturer.as_deref().is_none_or(is_label) {
        "manufacturer"
    } else if host.tags.len() > MAX_TAGS || !host.tags.iter().all(|tag| is_label(tag)) {
        "tags"
    } else {
        return Ok(());
    };
    Err(Error::Invalid {
        host: Some(host.id.clone()),
        field,
    })
}

pub(crate) fn id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

/// Whether a value may be a name, site, tag or other text of a host: nothing
/// that hides or reorders what is on screen.
pub fn is_label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value.trim() == value
        && !value.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}'
                    | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'
                    | '\u{e0000}'..='\u{e007f}')
        })
}

/// A plain host name or IP address: no options, tokens or login in it.
fn address(value: &str) -> bool {
    value.len() <= 253
        && value.starts_with(|c: char| c.is_ascii_alphanumeric() || c == ':')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

fn user(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-\\@$".contains(&b))
}

fn jump(value: &str) -> bool {
    value.len() <= 512 && value.split(',').all(hop)
}

fn hop(value: &str) -> bool {
    let (login, destination) = match value.rsplit_once('@') {
        Some((login, destination)) => (Some(login), destination),
        None => (None, value),
    };
    // A colon in the login would be a password.
    if !login.is_none_or(user) {
        return false;
    }
    let (host, port) = if let Some(rest) = destination.strip_prefix('[') {
        match rest.split_once(']') {
            Some((host, "")) => (host, None),
            Some((host, rest)) => match rest.strip_prefix(':') {
                Some(port) => (host, Some(port)),
                None => return false,
            },
            None => return false,
        }
    } else {
        match destination.split_once(':') {
            // More than one colon: an IPv6 address without a port.
            Some((host, port)) if !port.contains(':') => (host, Some(port)),
            _ => (destination, None),
        }
    };
    address(host) && port.is_none_or(|p| p.parse::<u16>().is_ok_and(|p| p != 0))
}

fn algorithm(value: &str) -> bool {
    value.len() <= 64
        && value.starts_with(|c: char| c.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@.-".contains(&b))
}
