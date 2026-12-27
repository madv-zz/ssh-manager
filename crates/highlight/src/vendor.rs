//! The built-in rules.

use regex::Regex;

use crate::{Colour, Vendor};

const BAD: &str =
    r"(?i)\*?\b(?:administratively down|down|failed|failure|denied|refused|unreachable)\b";
const GOOD: &str = r"(?i)\bup\b";
const WARNING: &str = r"(?i)\b(?:warning|warn|shutdown|inactive|flapping)\b";
const ADDRESS: &str = r"\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}(?:/[0-9]{1,2})?\b";

/// The interface names of each kind of device.
fn interfaces(vendor: Vendor) -> Option<&'static str> {
    match vendor {
        Vendor::Huawei => Some(
            r"\b(?:(?:XGigabitEthernet|GigabitEthernet|10GE|25GE|40GE|100GE)[0-9]+(?:/[0-9]+)+|Eth-Trunk[0-9]+|LoopBack[0-9]+|Vlanif[0-9]+)(?:\.[0-9]+)?\b",
        ),
        Vendor::H3c => Some(
            r"\b(?:(?:Ten-GigabitEthernet|GigabitEthernet|FortyGigE|HundredGigE)[0-9]+(?:/[0-9]+)+|Bridge-Aggregation[0-9]+|Vlan-interface[0-9]+|LoopBack[0-9]+)(?:\.[0-9]+)?\b",
        ),
        Vendor::Cisco => Some(
            r"\b(?:(?:TenGigabitEthernet|GigabitEthernet|FastEthernet|Te|Gi|Fa)[0-9]+(?:/[0-9]+)+|Port-channel[0-9]+|Loopback[0-9]+|Vlan[0-9]+)(?:\.[0-9]+)?\b",
        ),
        Vendor::Juniper => {
            Some(r"\b(?:(?:ge|xe|et)-[0-9]+/[0-9]+/[0-9]+|ae[0-9]+|lo[0-9]+|irb)(?:\.[0-9]+)?\b")
        }
        Vendor::Linux => Some(
            r"\b(?:(?:eth|wlan|bond|br|vlan|eno|ens)[0-9]+|enp[0-9]+s[0-9]+(?:f[0-9]+)?)(?:\.[0-9]+)?\b",
        ),
        Vendor::Other => None,
    }
}

pub(crate) fn rules(vendor: Vendor) -> Vec<(Regex, Colour)> {
    [
        Some((BAD, Colour::Red)),
        Some((GOOD, Colour::Green)),
        Some((WARNING, Colour::Yellow)),
        interfaces(vendor).map(|pattern| (pattern, Colour::Blue)),
        Some((ADDRESS, Colour::Cyan)),
    ]
    .into_iter()
    .flatten()
    .map(|(pattern, colour)| (Regex::new(pattern).expect("built-in pattern"), colour))
    .collect()
}
