//! Hosts grouped for display. Works on accepted hosts, so also offline.

use std::collections::BTreeMap;

use sync::Host;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grouping {
    Site,
    Region,
    Role,
    Tag,
}

/// Groups in the order of their names, hosts by name within a group. The group
/// `None`, first, holds the hosts without the attribute. A host with several
/// tags is in several groups.
pub fn group<'a>(
    hosts: impl IntoIterator<Item = &'a Host>,
    by: Grouping,
) -> BTreeMap<Option<&'a str>, Vec<&'a Host>> {
    let mut groups: BTreeMap<Option<&str>, Vec<&Host>> = BTreeMap::new();
    for host in hosts {
        let mut add = |key| groups.entry(key).or_default().push(host);
        match by {
            Grouping::Site => add(host.site.as_deref()),
            Grouping::Region => add(host.region.as_deref()),
            Grouping::Role => add(host.role.as_deref()),
            Grouping::Tag if host.tags.is_empty() => add(None),
            Grouping::Tag => host.tags.iter().for_each(|tag| add(Some(tag.as_str()))),
        }
    }
    for hosts in groups.values_mut() {
        hosts.sort_by_cached_key(|host| (host.name.to_lowercase(), host.id.clone()));
    }
    groups
}
