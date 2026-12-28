//! What the user accepted and rejected, and how a source differs from it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::format::{self, Host, List, MAX_BYTES, MAX_HOSTS};
use crate::{Edit, Error};

/// Accepted hosts can outnumber a source when removals were rejected.
const MAX_KEPT: usize = 2 * MAX_HOSTS;
const MAX_STATE_BYTES: usize = 4 * MAX_BYTES;
/// Remembered per warned host: enough to warn again, however many share a name.
const MAX_COMPARED: usize = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    New,
    Changed,
    Removed,
}

/// Why a change needs a closer look. Warned changes are never accepted in bulk.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Warning {
    /// The address or port differs from the accepted host with this id or name.
    Address,
    /// Another, a first or no longer a jump host.
    Jump,
    /// Old algorithms that were not allowed before.
    Weaker(Vec<String>),
}

/// One difference between the source and what is accepted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Change {
    /// The accepted host; `None` for a new one.
    pub old: Option<Host>,
    /// The host in the source; `None` for a removal.
    pub new: Option<Host>,
    pub warnings: Vec<Warning>,
}

impl Change {
    pub fn kind(&self) -> Kind {
        match (&self.old, &self.new) {
            (None, _) => Kind::New,
            (_, None) => Kind::Removed,
            _ => Kind::Changed,
        }
    }

    pub fn id(&self) -> &str {
        let host = self.new.as_ref().or(self.old.as_ref());
        host.map_or("", |host| &host.id)
    }
}

/// The state of one shared list for one user. The hosts in it are the ones to
/// show and connect to. The caller stores it (encrypted, with its own data).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct State {
    accepted: BTreeMap<String, Host>,
    /// Per id the value of the source that was refused; `None`: its removal.
    rejected: BTreeMap<String, Option<Host>>,
    /// Per id of a warned host that was not accepted: the other hosts it was
    /// compared with, as last accepted. Outlives their removal.
    compared: BTreeMap<String, Vec<Host>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    #[serde(default)]
    accepted: Vec<Host>,
    #[serde(default)]
    rejected: Vec<Rejected>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    compared: Vec<Compared>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Compared {
    id: String,
    hosts: Vec<Host>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rejected {
    id: String,
    host: Option<Host>,
}

impl State {
    pub fn hosts(&self) -> impl Iterator<Item = &Host> {
        self.accepted.values()
    }

    pub fn get(&self, id: &str) -> Option<&Host> {
        self.accepted.get(id)
    }

    /// The changes to decide on, in the order of the ids. Forgets rejections
    /// of values the source no longer has and remembers what warned hosts were
    /// compared with, so save the state afterwards.
    ///
    /// Removing or renaming a host that a warned one is compared with carries
    /// those warnings too, whether that one is still open or was rejected.
    pub fn review(&mut self, source: &List) -> Vec<Change> {
        let mut names: BTreeMap<String, Vec<&Host>> = BTreeMap::new();
        for host in self.accepted.values() {
            names
                .entry(host.name.to_lowercase())
                .or_default()
                .push(host);
        }
        // A state from before this was remembered has only the rejected value,
        // which the source may no longer have.
        for (id, value) in &self.rejected {
            if let Some(value) = value
                && !self.compared.contains_key(id)
            {
                let old = self.accepted.get(id);
                let found = compare(old, value, &names, Vec::new());
                if !found.warnings.is_empty() {
                    let hosts = kept(&found.others);
                    remember(&mut self.compared, id, hosts);
                }
            }
        }
        let accepted = &self.accepted;
        self.rejected.retain(|id, value| {
            source.get(id) == value.as_ref() && accepted.get(id) != value.as_ref()
        });

        let mut warned: BTreeMap<&str, Vec<Warning>> = BTreeMap::new();
        let mut held: BTreeMap<String, Vec<Warning>> = BTreeMap::new();
        for new in source.hosts() {
            let id = new.id.as_str();
            let old = accepted.get(id);
            if old == Some(new) {
                continue;
            }
            // A remembered host that is still accepted counts as it is now.
            let before = self
                .compared
                .get(id)
                .into_iter()
                .flatten()
                .map(|host| accepted.get(&host.id).unwrap_or(host))
                .collect();
            let found = compare(old, new, &names, before);
            if found.warnings.is_empty() {
                continue;
            }
            for other in &found.others {
                add(held.entry(other.id.clone()).or_default(), &found.warnings);
            }
            let hosts = kept(&found.others);
            warned.insert(id, found.warnings);
            remember(&mut self.compared, id, hosts);
        }

        let ids: BTreeSet<&str> = source
            .hosts()
            .map(|host| host.id.as_str())
            .chain(accepted.keys().map(String::as_str))
            .collect();
        ids.into_iter()
            .filter(|id| !self.rejected.contains_key(*id))
            .filter_map(|id| {
                let old = accepted.get(id);
                let new = source.get(id);
                if old == new {
                    return None;
                }
                let mut warnings = warned.remove(id).unwrap_or_default();
                let takes_name = old.is_some_and(|old| {
                    new.is_none_or(|new| new.name.to_lowercase() != old.name.to_lowercase())
                });
                if takes_name && let Some(held) = held.get(id) {
                    add(&mut warnings, held);
                }
                Some(Change {
                    old: old.cloned(),
                    new: new.cloned(),
                    warnings,
                })
            })
            .collect()
    }

    /// Accept exactly what the change shows.
    pub fn accept(&mut self, change: &Change) -> Result<(), Error> {
        self.fits(change)?;
        match &change.new {
            Some(host) => {
                format::check(host)?;
                self.accepted.insert(host.id.clone(), host.clone());
            }
            None => {
                self.accepted.remove(change.id());
            }
        }
        self.rejected.remove(change.id());
        self.compared.remove(change.id());
        Ok(())
    }

    /// Keep what is accepted now, until the source changes again.
    pub fn reject(&mut self, change: &Change) -> Result<(), Error> {
        self.fits(change)?;
        if let Some(host) = &change.new {
            format::check(host)?;
        }
        self.rejected
            .insert(change.id().to_owned(), change.new.clone());
        Ok(())
    }

    /// Accept everything without a warning and return the rest. That includes
    /// removals and renames that would take away what a warning compares
    /// against, see [`State::review`].
    pub fn accept_all(&mut self, changes: Vec<Change>) -> Result<Vec<Change>, Error> {
        let mut left = Vec::new();
        for change in changes {
            if change.warnings.is_empty() {
                self.accept(&change)?;
            } else {
                left.push(change);
            }
        }
        Ok(left)
    }

    /// Take over what this user just published.
    pub fn published(&mut self, edits: &[Edit]) {
        for edit in edits {
            let id = edit.id().to_owned();
            self.rejected.remove(&id);
            self.compared.remove(&id);
            match &edit.after {
                Some(host) => self.accepted.insert(id, host.clone()),
                None => self.accepted.remove(&id),
            };
        }
    }

    fn fits(&self, change: &Change) -> Result<(), Error> {
        if self.accepted.get(change.id()) == change.old.as_ref() && change.old != change.new {
            Ok(())
        } else {
            Err(Error::Stale)
        }
    }

    pub fn to_toml(&self) -> Result<String, Error> {
        let text = toml::to_string(&Stored {
            accepted: self.accepted.values().cloned().collect(),
            rejected: self
                .rejected
                .iter()
                .map(|(id, host)| Rejected {
                    id: id.clone(),
                    host: host.clone(),
                })
                .collect(),
            compared: self
                .compared
                .iter()
                .map(|(id, hosts)| Compared {
                    id: id.clone(),
                    hosts: hosts.clone(),
                })
                .collect(),
        })
        .map_err(|_| Error::Syntax(None))?;
        if text.len() > MAX_STATE_BYTES {
            return Err(Error::TooLarge);
        }
        Ok(text)
    }

    pub fn from_toml(text: &str) -> Result<Self, Error> {
        if text.len() > MAX_STATE_BYTES {
            return Err(Error::TooLarge);
        }
        let stored: Stored = format::parse(text)?;
        if stored.rejected.len() > MAX_KEPT || stored.compared.len() > MAX_KEPT {
            return Err(Error::TooLarge);
        }
        let mut rejected = BTreeMap::new();
        for entry in stored.rejected {
            if let Some(host) = &entry.host {
                format::check(host)?;
            }
            if !format::id(&entry.id) || entry.host.as_ref().is_some_and(|h| h.id != entry.id) {
                return Err(Error::Invalid {
                    host: None,
                    field: "rejected",
                });
            }
            rejected.insert(entry.id, entry.host);
        }
        let mut compared = BTreeMap::new();
        for entry in stored.compared {
            for host in &entry.hosts {
                format::check(host)?;
            }
            if !format::id(&entry.id) || entry.hosts.len() > MAX_COMPARED {
                return Err(Error::Invalid {
                    host: None,
                    field: "compared",
                });
            }
            compared.insert(entry.id, entry.hosts);
        }
        Ok(Self {
            accepted: format::by_id(stored.accepted, MAX_KEPT)?,
            rejected,
            compared,
        })
    }
}

struct Found<'a> {
    warnings: Vec<Warning>,
    /// The hosts with another id that `new` was compared with.
    others: Vec<&'a Host>,
}

/// Compare with the accepted host of the same id, for a new or renamed host
/// with those of the same name, and with what was compared before: a
/// replacement under a new id must not pass as something new.
fn compare<'a>(
    old: Option<&'a Host>,
    new: &Host,
    names: &BTreeMap<String, Vec<&'a Host>>,
    remembered: Vec<&'a Host>,
) -> Found<'a> {
    let name = new.name.to_lowercase();
    // The remembered ones first: they must not be crowded out.
    let mut others = remembered;
    if old.is_none_or(|old| old.name.to_lowercase() != name) {
        others.extend(names.get(&name).into_iter().flatten().copied());
    }
    let mut seen = BTreeSet::from([new.id.as_str()]);
    others.retain(|other| seen.insert(&other.id));
    let before: Vec<&Host> = old.into_iter().chain(others.iter().copied()).collect();
    let mut warnings = Vec::new();
    if before
        .iter()
        .any(|b| !b.address.eq_ignore_ascii_case(&new.address) || b.port != new.port)
    {
        warnings.push(Warning::Address);
    }
    let jump = if before.is_empty() {
        new.jump.is_some()
    } else {
        before.iter().any(|b| b.jump != new.jump)
    };
    if jump {
        warnings.push(Warning::Jump);
    }
    let weaker: Vec<String> = new
        .allow_old
        .iter()
        .filter(|a| before.is_empty() || before.iter().any(|b| !b.allow_old.contains(a)))
        .cloned()
        .collect();
    if !weaker.is_empty() {
        warnings.push(Warning::Weaker(weaker));
    }
    Found { warnings, others }
}

/// The hosts to remember out of those compared with.
fn kept(others: &[&Host]) -> Vec<Host> {
    others
        .iter()
        .take(MAX_COMPARED)
        .map(|&h| h.clone())
        .collect()
}

fn remember(compared: &mut BTreeMap<String, Vec<Host>>, id: &str, hosts: Vec<Host>) {
    if !hosts.is_empty() && (compared.len() < MAX_KEPT || compared.contains_key(id)) {
        compared.insert(id.to_owned(), hosts);
    }
}

fn add(to: &mut Vec<Warning>, warnings: &[Warning]) {
    for warning in warnings {
        if !to.contains(warning) {
            to.push(warning.clone());
        }
    }
}
