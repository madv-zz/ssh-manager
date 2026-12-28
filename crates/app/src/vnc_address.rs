//! `vnc://host[:port]` (through SSH) and `vnc+direct://host[:port]` (straight
//! over the network) written where a host name goes. Also in a basic build, so
//! that such a destination is never taken for something else.

use crate::remote;

const TUNNEL: &str = "vnc://";
const DIRECT: &str = "vnc+direct://";

#[derive(Debug, Eq, PartialEq)]
pub struct Address {
    /// Not through SSH, so not encrypted.
    pub direct: bool,
    /// The SSH destination, or for a direct connection the VNC server.
    pub host: String,
    /// The TCP port of the VNC server.
    pub port: u16,
}

fn split(text: &str) -> Option<(&'static str, &str)> {
    [TUNNEL, DIRECT]
        .into_iter()
        .find_map(|scheme| Some((scheme, text.strip_prefix(scheme)?)))
}

pub fn parse(text: &str) -> Option<Address> {
    let (scheme, rest) = split(text)?;
    let (host, port) = remote::host_port(rest)?;
    let port = port.unwrap_or(5900);
    let usable = !host.starts_with('-') && !host.contains('@');
    usable.then(|| Address {
        direct: scheme == DIRECT,
        host: host.to_owned(),
        port,
    })
}

/// The destination that opens the screen of a listed host through SSH.
pub fn tunnelled(host: &str) -> String {
    if host.contains(':') {
        format!("{TUNNEL}[{host}]")
    } else {
        format!("{TUNNEL}{host}")
    }
}
