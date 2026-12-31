//! The accepted NetBox hosts in the host list: by site group, then site, and
//! the device type that the manufacturer stands for.

use std::collections::BTreeMap;

use linesender::Vendor;
use sync::Host;

use crate::cli::Target;
use crate::netbox_source;
use crate::sidebar::HostEntry;

/// How many bytes two names begin alike.
fn common(a: &str, b: &str) -> usize {
    let same = a.chars().zip(b.chars()).take_while(|(a, b)| a == b);
    same.map(|(c, _)| c.len_utf8()).sum()
}

/// Per site what it is shown as: its name, and beside it the start that the
/// names of its devices share, when there is one. Names of sites can be mere
/// numbers. Virtual machines do not count.
pub fn site_labels<'a>(hosts: impl IntoIterator<Item = &'a Host>) -> BTreeMap<&'a str, String> {
    let mut shared: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    for host in hosts {
        let Some(site) = host.site.as_deref() else {
            continue;
        };
        let start = shared.entry(site).or_default();
        if host.id.starts_with("netbox:device:") {
            let name = host.name.as_str();
            *start = Some(start.map_or(name, |s| &s[..common(s, name)]));
        }
    }
    shared
        .into_iter()
        .map(|(site, start)| {
            let prefix = start
                .and_then(|s| s.rsplit_once('.'))
                .map(|(prefix, _)| prefix)
                .filter(|p| !p.is_empty() && *p != site);
            let label = prefix.map_or_else(|| site.to_owned(), |p| format!("{site} ({p})"));
            (site, label)
        })
        .collect()
}

/// The hosts as the list shows them, with where a click on each goes.
pub fn entries(hosts: &[Host], folder: &str) -> Vec<(HostEntry, Target)> {
    let labels = site_labels(hosts);
    hosts
        .iter()
        .map(|host| {
            let (mut entry, target) = netbox_source::entry(host);
            entry.folder = match &host.site_group {
                Some(group) => format!("{folder} / {group}"),
                None => folder.to_owned(),
            };
            if let Some(label) = host.site.as_deref().and_then(|s| labels.get(s)) {
                entry.site.clone_from(label);
                entry.sub.clone_from(label);
            }
            (entry, target)
        })
        .collect()
}

fn vendor(manufacturer: &str) -> Vendor {
    let name = manufacturer.to_ascii_lowercase();
    [Vendor::Huawei, Vendor::H3c, Vendor::Cisco, Vendor::Juniper]
        .into_iter()
        .find(|v| name.starts_with(&v.name().to_ascii_lowercase()))
        .unwrap_or_default()
}

/// Name, address and device type of the hosts whose maker is known.
pub fn devices(hosts: &[Host]) -> Vec<(String, String, Vendor)> {
    hosts
        .iter()
        .filter_map(|host| {
            let vendor = vendor(host.manufacturer.as_deref()?);
            let known = vendor != Vendor::Other;
            known.then(|| (host.name.clone(), host.address.clone(), vendor))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(site: &str, kind: &str, name: &str) -> Host {
        Host {
            id: format!("netbox:{kind}:{name}"),
            name: name.to_owned(),
            site: Some(site.to_owned()),
            ..Host::default()
        }
    }

    #[test]
    fn a_site_is_labelled_by_what_its_devices_share() {
        let hosts = [
            device("101", "device", "ex.abc.er1"),
            device("101", "device", "ex.abc.ups1"),
            device("101", "vm", "other.example.com"),
            device("102", "device", "ex.abc.er1"),
            device("102", "device", "ex.abd.er1"),
            device("103", "device", "one"),
            device("104", "device", "é.x.a"),
            device("104", "device", "è.x.a"),
        ];
        let labels = site_labels(&hosts);
        assert_eq!(labels["101"], "101 (ex.abc)");
        assert_eq!(labels["102"], "102 (ex)");
        assert_eq!(labels["103"], "103");
        assert_eq!(labels["104"], "104");
    }

    #[test]
    fn a_manufacturer_gives_a_device_type() {
        assert_eq!(vendor("Huawei Technologies"), Vendor::Huawei);
        assert_eq!(vendor("H3C"), Vendor::H3c);
        assert_eq!(vendor("Cisco"), Vendor::Cisco);
        assert_eq!(vendor("Juniper Networks"), Vendor::Juniper);
        assert_eq!(vendor("Radios and Sons"), Vendor::Other);
    }
}
