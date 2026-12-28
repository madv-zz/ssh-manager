//! Destinations that open a screen instead of a terminal: `vnc://`,
//! `vnc+direct://` and `rdp://`. Read the same way for all of them, also in a
//! build without VNC or Remote Desktop, so that such a destination is never
//! taken for something else.

use std::net::IpAddr;

use crate::cli::Target;

pub const RDP: &str = "rdp://";
const SCHEMES: [&str; 3] = ["vnc://", "vnc+direct://", RDP];

/// `[user@]scheme://[user@]host`. `None` when the text names no screen;
/// `Some(None)` when it does but cannot be used.
pub(crate) fn destination(text: &str) -> Option<Option<Target>> {
    let lower = text.to_ascii_lowercase();
    let (at, scheme) = SCHEMES
        .into_iter()
        .find_map(|scheme| Some((lower.find(scheme)?, scheme)))?;
    let before = match &text[..at] {
        "" => None,
        before => Some(before.strip_suffix('@')?),
    };
    let rest = &text[at + scheme.len()..];
    let (inside, host) = match rest.rsplit_once('@') {
        Some((user, host)) => (Some(user), host),
        None => (None, rest),
    };
    let user = match (before, inside) {
        (Some(_), Some(_)) => return Some(None),
        (before, inside) => before.or(inside),
    };
    // A password in the address would be shown and logged as a user name.
    let bad = |user: &str| user.is_empty() || user.contains(':');
    if host.is_empty() || host.starts_with('-') || user.is_some_and(bad) {
        return Some(None);
    }
    Some(Some(Target {
        host: format!("{scheme}{host}"),
        user: user.map(str::to_owned),
        ..Target::default()
    }))
}

/// `host[:port]` of what follows the scheme; an IPv6 address is written in
/// brackets to give a port.
pub(crate) fn host_port(rest: &str) -> Option<(&str, Option<u16>)> {
    let rest = rest.trim_end_matches('/');
    let (host, port) = match rest.strip_prefix('[') {
        Some(bracketed) => {
            let (host, after) = bracketed.split_once(']')?;
            match after.strip_prefix(':') {
                Some(port) => (host, Some(port)),
                None if after.is_empty() => (host, None),
                None => return None,
            }
        }
        None => match rest.split_once(':') {
            Some((host, port)) if !port.contains(':') => (host, Some(port)),
            _ => (rest, None),
        },
    };
    let port = match port {
        Some(port) => Some(port.parse().ok().filter(|&p| p != 0)?),
        None => None,
    };
    (!host.is_empty()).then_some((host, port))
}

/// The host behind a screen destination; `None` for any other destination.
pub fn host_of(target: &str) -> Option<&str> {
    let rest = SCHEMES
        .into_iter()
        .find_map(|scheme| target.strip_prefix(scheme))?;
    host_port(rest).map(|(host, _)| host)
}

/// One writing for a host: names have no case and may end in a dot, and an
/// address has one canonical form.
pub(crate) fn normal(host: &str) -> String {
    let host = host.trim_end_matches('.').to_lowercase();
    match host.parse::<IpAddr>() {
        Ok(address) => address.to_string(),
        Err(_) => host,
    }
}
