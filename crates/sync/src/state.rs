//! What the user accepted and rejected, and how a source differs from it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::format::{self, Host, List, MAX_BYTES, MAX_HOSTS};
use crate::{Edit, Error};

/// Accepted hosts can outnumber a source when removals were rejected.
const MAX_KEPT: usize = 2 * MAX_HOSTS;
const MAX_STATE_BYTES: usize = 4 * MAX_BYTES;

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
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    #[serde(default)]
    accepted: Vec<Host>,
    #[serde(default)]
    rejected: Vec<Rejected>,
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
    /// of values the source no longer has, so save the state afterwards.
    pub fn review(&mut self, source: &List) -> Vec<Change> {
        let accepted = &self.accepted;
        self.rejected.retain(|id, value| {
            source.get(id) == value.as_ref() && accepted.get(id) != value.as_ref()
        });
        let ids: BTreeSet<&str> = source
            .hosts()
            .map(|host| host.id.as_str())
            .chain(self.accepted.keys().map(String::as_str))
            .collect();
        let mut names: BTreeMap<String, Vec<&Host>> = BTreeMap::new();
        for host in self.accepted.values() {
            names
                .entry(host.name.to_lowercase())
                .or_default()
                .push(host);
        }
        ids.into_iter()
            .filter(|id| !self.rejected.contains_key(*id))
            .filter_map(|id| {
                let old = self.accepted.get(id);
                let new = source.get(id);
                (old != new).then(|| Change {
                    old: old.cloned(),
                    new: new.cloned(),
                    warnings: new.map_or_else(Vec::new, |new| warnings(old, new, &names)),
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

    /// Accept everything without a warning and return the rest. A removal or
    /// rename that would take away what a warning compares against also stays,
    /// or a second "accept all" would let the warned host through.
    pub fn accept_all(&mut self, changes: Vec<Change>) -> Result<Vec<Change>, Error> {
        let warned: BTreeSet<String> = changes
            .iter()
            .filter(|change| !change.warnings.is_empty())
            .filter_map(|change| change.new.as_ref())
            .map(|host| host.name.to_lowercase())
            .collect();
        let mut left = Vec::new();
        for change in changes {
            let holds_name = change
                .old
                .as_ref()
                .is_some_and(|old| warned.contains(&old.name.to_lowercase()));
            if change.warnings.is_empty() && !holds_name {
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
        if stored.rejected.len() > MAX_KEPT {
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
        Ok(Self {
            accepted: format::by_id(stored.accepted, MAX_KEPT)?,
            rejected,
        })
    }
}

/// Compare with the accepted host of the same id and, for a new or renamed
/// host, with those of the same name: a replacement under a new id must not
/// pass as something new.
fn warnings(old: Option<&Host>, new: &Host, names: &BTreeMap<String, Vec<&Host>>) -> Vec<Warning> {
    let name = new.name.to_lowercase();
    let mut before: Vec<&Host> = old.into_iter().collect();
    if old.is_none_or(|old| old.name.to_lowercase() != name) {
        before.extend(names.get(&name).into_iter().flatten().copied());
    }
    let mut found = Vec::new();
    if before
        .iter()
        .any(|b| !b.address.eq_ignore_ascii_case(&new.address) || b.port != new.port)
    {
        found.push(Warning::Address);
    }
    let jump = if before.is_empty() {
        new.jump.is_some()
    } else {
        before.iter().any(|b| b.jump != new.jump)
    };
    if jump {
        found.push(Warning::Jump);
    }
    let weaker: Vec<String> = new
        .allow_old
        .iter()
        .filter(|a| before.is_empty() || before.iter().any(|b| !b.allow_old.contains(a)))
        .cloned()
        .collect();
    if !weaker.is_empty() {
        found.push(Warning::Weaker(weaker));
    }
    found
}
