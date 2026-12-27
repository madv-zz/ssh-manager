//! Which hosts of a list the user already has, by address or name.

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;

use sync::Host;

/// A host the user already has, from any source.
#[derive(Clone, Copy, Debug)]
pub struct Known<'a> {
    /// The caller's own reference, given back in [`Matched`].
    pub key: &'a str,
    pub name: &'a str,
    /// IP address or host name.
    pub address: &'a str,
}

/// How sure a match is, the strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Match {
    AddressAndName,
    /// The same address under another name.
    Address,
    /// The same name with another address: worth showing to the user.
    Name,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Matched<'a> {
    /// The id of the host in the list.
    pub id: &'a str,
    pub key: &'a str,
    pub how: Match,
}

/// All matches, per host the strongest first. Nothing is merged: the caller
/// decides what a match means.
pub fn match_hosts<'a>(
    hosts: impl IntoIterator<Item = &'a Host>,
    known: &[Known<'a>],
) -> Vec<Matched<'a>> {
    let mut addresses: HashMap<String, Vec<usize>> = HashMap::new();
    let mut names: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, one) in known.iter().enumerate() {
        addresses
            .entry(address(one.address))
            .or_default()
            .push(index);
        for name in [one.name, one.address] {
            if name.parse::<IpAddr>().is_err() {
                names.entry(short(name)).or_default().push(index);
            }
        }
    }
    let mut all = Vec::new();
    for host in hosts {
        // Per known host: (same address, same name).
        let mut found: BTreeMap<usize, (bool, bool)> = BTreeMap::new();
        for &index in addresses.get(&address(&host.address)).into_iter().flatten() {
            found.entry(index).or_default().0 = true;
        }
        for &index in names.get(&short(&host.name)).into_iter().flatten() {
            let one = &known[index];
            if same_name(&host.name, one.name) || same_name(&host.name, one.address) {
                found.entry(index).or_default().1 = true;
            }
        }
        let mut matches: Vec<Matched<'a>> = found
            .into_iter()
            .map(|(index, found)| Matched {
                id: &host.id,
                key: known[index].key,
                how: match found {
                    (true, true) => Match::AddressAndName,
                    (true, false) => Match::Address,
                    _ => Match::Name,
                },
            })
            .collect();
        matches.sort_by_key(|m| m.how);
        all.append(&mut matches);
    }
    all
}

/// IPv6 can be written in more than one way.
fn address(value: &str) -> String {
    value
        .parse::<IpAddr>()
        .map_or_else(|_| value.to_ascii_lowercase(), |ip| ip.to_string())
}

fn short(name: &str) -> String {
    name.split('.').next().unwrap_or_default().to_lowercase()
}

/// Equal, or one is the first label of the other: `sw1` and `sw1.example.com`,
/// but not the same label in two domains.
fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    b.parse::<IpAddr>().is_err()
        && (a == b || (!a.contains('.') || !b.contains('.')) && short(&a) == short(&b))
}
