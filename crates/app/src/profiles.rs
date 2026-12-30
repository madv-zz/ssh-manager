//! Profiles: a default user, vault key and device type for a group of hosts.
//!
//! A profile only fills in what the host itself, the SSH configuration and the
//! list leave open. It holds nothing that allows more: no algorithms,
//! exceptions, passwords or jump hosts. It lives in the vault; no list from
//! elsewhere can add or change one.

use linesender::Vendor;
use serde::{Deserialize, Serialize};

use crate::console_session::{self, Address};
use crate::remote;
use crate::resolve::names;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostProfile {
    pub name: String,
    /// Host patterns, as for keys and passwords.
    pub hosts: String,
    /// One pattern for the tag of the host.
    pub tag: String,
    /// Empty: none.
    pub user: String,
    /// The name of a key in the vault; empty: none.
    pub key: String,
    /// The name of a [`Vendor`]; empty: none.
    pub device: String,
}

/// How a session was picked: the name in the list and the tag its source gave.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub name: String,
    pub tag: String,
}

/// What the profiles give a host.
#[derive(Debug, Default, PartialEq)]
pub struct Defaults<'a> {
    pub user: Option<&'a str>,
    pub key: Option<&'a str>,
    pub device: Option<Vendor>,
}

impl HostProfile {
    /// Whether the patterns or the tag name a host known by these names. An
    /// exclusion of any of them counts.
    pub fn matches(&self, known: &[&str], tag: &str) -> bool {
        let known = || known.iter().copied().filter(|name| !name.is_empty());
        let excluded = self
            .hosts
            .split([' ', ','])
            .filter_map(|pattern| pattern.strip_prefix('!'))
            .any(|pattern| match pattern.strip_prefix("tag:") {
                Some(pattern) => !tag.is_empty() && hostlist::matches(pattern, tag),
                None => known().any(|name| hostlist::matches(pattern, name)),
            });
        let own = self.tag.trim();
        !excluded
            && (known().any(|name| names(&self.hosts, name, tag))
                || (!own.is_empty() && !tag.is_empty() && hostlist::matches(own, tag)))
    }
}

/// Per field, the first profile in the user's order that matches and sets it.
pub fn defaults<'a>(profiles: &'a [HostProfile], known: &[&str], tag: &str) -> Defaults<'a> {
    let mut found = Defaults::default();
    for profile in profiles.iter().filter(|p| p.matches(known, tag)) {
        let set = |value: &'a str| Some(value.trim()).filter(|v| !v.is_empty());
        found.user = found.user.or_else(|| set(&profile.user));
        found.key = found.key.or_else(|| set(&profile.key));
        found.device = found
            .device
            .or_else(|| Vendor::ALL.into_iter().find(|v| v.name() == profile.device));
    }
    found
}

/// The profiles that would give a host its user or key: the name of each with
/// what it gives.
pub fn choosing<'a>(
    profiles: &'a [HostProfile],
    known: &[&str],
    tag: &str,
) -> Vec<(&'a str, Option<&'a str>, Option<&'a str>)> {
    let Defaults {
        mut user, mut key, ..
    } = defaults(profiles, known, tag);
    let matching = profiles.iter().filter(|p| p.matches(known, tag));
    matching
        .filter_map(|profile| {
            let user = user.take_if(|user| profile.user.trim() == *user);
            let key = key.take_if(|key| profile.key.trim() == *key);
            (user.is_some() || key.is_some()).then_some((profile.name.as_str(), user, key))
        })
        .collect()
}

/// The host of a destination, without the scheme and port of a screen or of
/// telnet.
pub fn bare(destination: &str) -> String {
    match console_session::address(destination) {
        Some(Address::Telnet { host, .. }) => host,
        _ => remote::host_of(destination)
            .unwrap_or(destination)
            .to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(hosts: &str, tag: &str) -> HostProfile {
        HostProfile {
            hosts: hosts.to_owned(),
            tag: tag.to_owned(),
            ..HostProfile::default()
        }
    }

    #[test]
    fn matches_name_address_or_tag() {
        let p = profile("sw-*, *-core*,*-olt-?", "");
        assert!(p.matches(&["sw-1"], ""));
        assert!(p.matches(&["lab-core2.example.com"], ""));
        assert!(p.matches(&["a-olt-3"], ""));
        assert!(p.matches(&["old core", "sw-9"], ""), "by address");
        assert!(!p.matches(&["a-olt-33", "router"], ""));
        let p = profile("", "lab-*");
        assert!(p.matches(&["any"], "lab-1"));
        assert!(!p.matches(&["lab-1"], ""));
        let p = profile("tag:vrp", "");
        assert!(p.matches(&["any"], "vrp"));
        // Nothing to match on names no host.
        assert!(!profile("", "").matches(&["any"], "tag"));
    }

    #[test]
    fn an_exclusion_counts_for_every_name_and_for_the_tag() {
        let p = profile("sw-*, !lab*", "core");
        assert!(!p.matches(&["lab 1", "sw-1"], ""));
        assert!(!p.matches(&["lab 1"], "core"));
        assert!(p.matches(&["x"], "core"));
        assert!(!profile("sw-*, !tag:old", "").matches(&["sw-1"], "old"));
    }

    #[test]
    fn each_field_comes_from_the_first_matching_profile_that_has_it() {
        let make = |hosts: &str, user: &str, key: &str, device: &str| HostProfile {
            user: user.to_owned(),
            key: key.to_owned(),
            device: device.to_owned(),
            ..profile(hosts, "")
        };
        let all = [
            make("other", "nobody", "no", "Linux"),
            make("sw-*", "first", "", ""),
            make("*", "second", "lab", "Cisco"),
        ];
        let found = defaults(&all, &["sw-1"], "");
        assert_eq!(found.user, Some("first"));
        assert_eq!(found.key, Some("lab"));
        assert_eq!(found.device, Some(Vendor::Cisco));
        assert_eq!(defaults(&all[..1], &["sw-1"], ""), Defaults::default());
    }

    #[test]
    fn a_destination_without_scheme_and_port() {
        assert_eq!(bare("sw-1"), "sw-1");
        assert_eq!(bare("telnet://sw-1:2007"), "sw-1");
        assert_eq!(bare("vnc://sw-1:5901"), "sw-1");
    }
}
