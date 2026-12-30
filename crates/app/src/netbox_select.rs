//! Which of the fetched NetBox hosts are imported. Works on what one fetch
//! gave, so another choice needs no new fetch.

use std::collections::{BTreeMap, BTreeSet};

use netbox::Inventory;
use serde::{Deserialize, Serialize};
use sync::{Access, Change, Host, Kind, List};

/// A kind of value hosts are chosen by.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum By {
    Role,
    #[default]
    SiteGroup,
    Region,
    Site,
    Tag,
    Manufacturer,
}

impl By {
    pub const ALL: [Self; 6] = [
        Self::SiteGroup,
        Self::Role,
        Self::Region,
        Self::Site,
        Self::Tag,
        Self::Manufacturer,
    ];

    /// The values of this kind a host has: none, one, or for tags several.
    fn of(self, host: &Host) -> impl Iterator<Item = &str> {
        let one = match self {
            Self::Role => host.role.as_deref(),
            Self::SiteGroup => host.site_group.as_deref(),
            Self::Region => host.region.as_deref(),
            Self::Site => host.site.as_deref(),
            Self::Manufacturer => host.manufacturer.as_deref(),
            Self::Tag => None,
        };
        let tags: &[String] = if self == Self::Tag { &host.tags } else { &[] };
        one.into_iter().chain(tags.iter().map(String::as_str))
    }
}

/// Values per kind.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub role: BTreeSet<String>,
    pub site_group: BTreeSet<String>,
    pub region: BTreeSet<String>,
    pub site: BTreeSet<String>,
    pub tag: BTreeSet<String>,
    pub manufacturer: BTreeSet<String>,
}

impl Rules {
    pub fn get(&self, by: By) -> &BTreeSet<String> {
        match by {
            By::Role => &self.role,
            By::SiteGroup => &self.site_group,
            By::Region => &self.region,
            By::Site => &self.site,
            By::Tag => &self.tag,
            By::Manufacturer => &self.manufacturer,
        }
    }

    pub fn get_mut(&mut self, by: By) -> &mut BTreeSet<String> {
        match by {
            By::Role => &mut self.role,
            By::SiteGroup => &mut self.site_group,
            By::Region => &mut self.region,
            By::Site => &mut self.site,
            By::Tag => &mut self.tag,
            By::Manufacturer => &mut self.manufacturer,
        }
    }
}

/// What the vault keeps of the choice. Empty: everything.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Selection {
    pub include: Rules,
    pub exclude: Rules,
    /// `*` and `?` patterns separated by commas or spaces: only the sites that
    /// have a device with such a name.
    pub device_names: String,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.patterns().next().is_none()
            && By::ALL
                .into_iter()
                .all(|by| self.include.get(by).is_empty() && self.exclude.get(by).is_empty())
    }

    fn patterns(&self) -> impl Iterator<Item = String> {
        self.device_names
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|p| !p.is_empty())
            .map(str::to_lowercase)
    }

    /// The sites with a device that a pattern names; `None` without patterns.
    fn named_sites<'a>(&self, device_sites: &'a [(String, String)]) -> Option<BTreeSet<&'a str>> {
        let patterns: Vec<String> = self.patterns().collect();
        (!patterns.is_empty()).then(|| {
            device_sites
                .iter()
                .filter(|(_, name)| {
                    let name = name.to_lowercase();
                    patterns.iter().any(|p| hostlist::matches(p, &name))
                })
                .map(|(site, _)| site.as_str())
                .collect()
        })
    }

    /// Whether a host is imported; `sites` as from [`Selection::named_sites`].
    fn takes(&self, host: &Host, sites: Option<&BTreeSet<&str>>) -> bool {
        sites.is_none_or(|sites| host.site.as_deref().is_some_and(|s| sites.contains(s)))
            && By::ALL.into_iter().all(|by| {
                let (include, exclude) = (self.include.get(by), self.exclude.get(by));
                (include.is_empty() || by.of(host).any(|v| include.contains(v)))
                    && !by.of(host).any(|v| exclude.contains(v))
            })
    }
}

/// One fetch, kept while its window shows it.
pub struct Fetched {
    inventory: Inventory,
    /// Per kind the values the hosts have, with how many have each.
    counts: Vec<(By, BTreeMap<String, usize>)>,
    /// An example of device name patterns, from the names that were read.
    example: Option<String>,
}

impl Fetched {
    pub fn new(inventory: Inventory) -> Self {
        let counts = By::ALL
            .into_iter()
            .map(|by| {
                let mut counts = BTreeMap::new();
                for value in inventory.list.hosts().flat_map(|host| by.of(host)) {
                    *counts.entry(value.to_owned()).or_insert(0) += 1;
                }
                (by, counts)
            })
            .collect();
        let names = inventory.device_sites.iter().map(|(_, name)| name.as_str());
        let example = example(names);
        Self {
            inventory,
            counts,
            example,
        }
    }

    pub fn example(&self) -> Option<&str> {
        self.example.as_deref()
    }

    pub fn counts(&self, by: By) -> Option<&BTreeMap<String, usize>> {
        let found = self.counts.iter().find(|(kind, _)| *kind == by);
        found.map(|(_, counts)| counts)
    }

    pub fn hosts(&self) -> impl Iterator<Item = &Host> {
        self.inventory.list.hosts()
    }

    pub fn skipped(&self) -> usize {
        self.inventory.skipped.len()
    }

    /// The hosts the selection takes, as the source to review. `None` cannot
    /// happen for a part of a list that was accepted as one.
    pub fn selected(&self, selection: &Selection) -> Option<List> {
        let sites = selection.named_sites(&self.inventory.device_sites);
        let hosts = self.hosts().filter(|h| selection.takes(h, sites.as_ref()));
        List::new(Access::Everyone, hosts.cloned().collect()).ok()
    }

    /// How many hosts the selection takes.
    pub fn count(&self, selection: &Selection) -> usize {
        let sites = selection.named_sites(&self.inventory.device_sites);
        self.hosts()
            .filter(|h| selection.takes(h, sites.as_ref()))
            .count()
    }

    /// The removals of hosts NetBox still has: the selection leaves them out.
    pub fn outside(&self, changes: &[Change]) -> usize {
        changes
            .iter()
            .filter(|c| c.kind() == Kind::Removed && self.inventory.list.get(c.id()).is_some())
            .count()
    }
}

/// Patterns for the two most common kinds in names such as `a-core1`: what
/// follows the last separator, without its number.
fn example<'a>(names: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut kinds = BTreeMap::new();
    for name in names {
        let Some(at) = name.rfind(['.', '-', '_']) else {
            continue;
        };
        let (separator, last) = name[at..].split_at(1);
        let kind = last.trim_end_matches(|c: char| c.is_ascii_digit());
        // A kind is a short word; a number or a whole word says nothing.
        if (2..=6).contains(&kind.len()) && kind.chars().all(|c| c.is_ascii_alphabetic()) {
            let pattern = format!("*{separator}{}*", kind.to_ascii_lowercase());
            *kinds.entry(pattern).or_insert(0_usize) += 1;
        }
    }
    let mut kinds: Vec<(String, usize)> = kinds.into_iter().collect();
    // Stable: equally common ones stay in the order of the alphabet.
    kinds.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let patterns: Vec<String> = kinds.into_iter().take(2).map(|(p, _)| p).collect();
    (!patterns.is_empty()).then(|| patterns.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(id: u32, site: &str, group: &str, tags: &[&str]) -> Host {
        Host {
            id: format!("netbox:device:{id}"),
            name: format!("ex-{site}-sw{id}"),
            address: format!("192.0.2.{id}"),
            port: 22,
            site: Some(site.to_owned()),
            site_group: Some(group.to_owned()),
            tags: tags.iter().map(|&t| t.to_owned()).collect(),
            ..Host::default()
        }
    }

    fn set(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(|&v| v.to_owned()).collect()
    }

    fn takes(selection: &Selection, host: &Host) -> bool {
        let devices = vec![
            ("one".to_owned(), "EX-ONE-CORE1".to_owned()),
            ("two".to_owned(), "ex-two-sw1".to_owned()),
        ];
        selection.takes(host, selection.named_sites(&devices).as_ref())
    }

    #[test]
    fn kinds_combine_and_leaving_out_wins() {
        let (a, b) = (
            host(1, "one", "Alpha", &["x", "y"]),
            host(2, "two", "Beta", &[]),
        );
        let mut selection = Selection::default();
        assert!(selection.is_empty() && takes(&selection, &a) && takes(&selection, &b));
        selection.include.site_group = set(&["Alpha", "Beta"]);
        assert!(takes(&selection, &a) && takes(&selection, &b));
        selection.include.tag = set(&["y"]);
        assert!(takes(&selection, &a) && !takes(&selection, &b));
        selection.exclude.tag = set(&["x"]);
        assert!(!takes(&selection, &a));
        assert!(!selection.is_empty());
    }

    #[test]
    fn the_example_comes_from_the_names() {
        let names = [
            "a-sw1", "b-sw12", "c.ap3", "d-core1", "e-sw2", "f.ap1", "plain", "g-7",
        ];
        assert_eq!(example(names.into_iter()).as_deref(), Some("*-sw*, *.ap*"));
        assert_eq!(example(["plain", "x-12"].into_iter()), None);
    }

    #[test]
    fn a_pattern_takes_the_whole_site() {
        let selection = Selection {
            device_names: "*-core*, *-ups?".to_owned(),
            ..Selection::default()
        };
        assert!(takes(&selection, &host(1, "one", "Alpha", &[])));
        assert!(!takes(&selection, &host(2, "two", "Alpha", &[])));
        let nowhere = Host {
            site: None,
            ..host(3, "one", "Alpha", &[])
        };
        assert!(!takes(&selection, &nowhere));
    }
}
