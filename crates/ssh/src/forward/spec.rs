//! Forwards as `ssh_config` writes them: `LocalForward`, `RemoteForward` and
//! `DynamicForward`.
//!
//! Sockets on a path and the SOCKS form of `RemoteForward` are not offered.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use super::{RemoteListen, Tunnel, local, remote, socks};
use crate::{Connection, Error};

/// One forward from a configuration file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Forward {
    Local {
        listen: SocketAddr,
        host: String,
        port: u16,
    },
    Remote {
        /// The address on the server, as it is sent to it.
        address: String,
        listen: u16,
        host: String,
        port: u16,
    },
    Dynamic {
        listen: SocketAddr,
    },
}

/// Why a line of the configuration cannot be used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpecError {
    /// Not of the form `[address:]port host:port`.
    Form,
    Address,
    Port,
    Host,
    /// A SOCKS proxy has no password, so it only listens on this computer.
    OpenProxy,
}

impl Forward {
    /// The value of a `LocalForward` line: `[address:]port host:port`. Without
    /// an address it listens on the loopback interface.
    pub fn parse_local(value: &str) -> Result<Self, SpecError> {
        let (listen, target) = two(value)?;
        let listen = here(listen)?;
        let (host, port) = destination(target)?;
        Ok(Self::Local { listen, host, port })
    }

    /// The value of a `RemoteForward` line. Port 0 lets the server choose.
    pub fn parse_remote(value: &str) -> Result<Self, SpecError> {
        let (listen, target) = two(value)?;
        let (address, listen) = split_listen(listen)?;
        let address = match address {
            None => "localhost",
            // What OpenSSH sends to mean every interface.
            Some("*" | "") => "",
            Some(address) => checked_host(address)?,
        }
        .to_owned();
        let (host, port) = destination(target)?;
        Ok(Self::Remote {
            address,
            listen,
            host,
            port,
        })
    }

    /// The value of a `DynamicForward` line: `[address:]port`.
    pub fn parse_dynamic(value: &str) -> Result<Self, SpecError> {
        let mut words = value.split_whitespace();
        let (Some(listen), None) = (words.next(), words.next()) else {
            return Err(SpecError::Form);
        };
        let listen = here(listen)?;
        if !listen.ip().is_loopback() {
            return Err(SpecError::OpenProxy);
        }
        Ok(Self::Dynamic { listen })
    }

    /// Whether others than this computer, or than the server, may get in.
    /// The user should be told before such a forward is started.
    pub fn exposed(&self) -> bool {
        match self {
            Self::Local { listen, .. } | Self::Dynamic { listen } => !listen.ip().is_loopback(),
            Self::Remote { address, .. } => {
                address != "localhost"
                    && !address.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
            }
        }
    }

    /// Start the tunnel. Its state is followed with [`Tunnel::watch`].
    pub async fn start(&self, connection: Arc<Connection>) -> Result<Tunnel, Error> {
        match self {
            Self::Local { listen, host, port } => local(connection, *listen, host, *port).await,
            Self::Remote {
                address,
                listen,
                host,
                port,
            } => {
                let listen = RemoteListen::from((address.as_str(), *listen));
                remote(connection, listen, host, *port).await
            }
            Self::Dynamic { listen } => socks(connection, *listen).await,
        }
    }
}

fn two(value: &str) -> Result<(&str, &str), SpecError> {
    let mut words = value.split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some(first), Some(second), None) => Ok((first, second)),
        _ => Err(SpecError::Form),
    }
}

/// `port`, `address:port` or `[address]:port`.
fn split_listen(text: &str) -> Result<(Option<&str>, u16), SpecError> {
    let (address, port) = match text.rsplit_once(':') {
        None => (None, text),
        Some((address, port)) => (Some(unbracket(address)?), port),
    };
    Ok((address, number(port)?))
}

/// Where to listen on this computer.
fn here(text: &str) -> Result<SocketAddr, SpecError> {
    let (address, port) = split_listen(text)?;
    if port == 0 {
        return Err(SpecError::Port);
    }
    let ip = match address {
        None | Some("localhost") => IpAddr::V4(Ipv4Addr::LOCALHOST),
        Some("*" | "") => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        // Names are not looked up: that could listen anywhere.
        Some(address) => address
            .parse()
            .or_else(|_| address.parse::<Ipv6Addr>().map(IpAddr::V6))
            .map_err(|_| SpecError::Address)?,
    };
    Ok(SocketAddr::new(ip, port))
}

/// `host:port` or `[address]:port`.
fn destination(text: &str) -> Result<(String, u16), SpecError> {
    let (host, port) = text.rsplit_once(':').ok_or(SpecError::Form)?;
    let host = checked_host(unbracket(host)?)?.to_owned();
    match number(port)? {
        0 => Err(SpecError::Port),
        port => Ok((host, port)),
    }
}

/// An address with colons has to be in brackets, or it is not clear where it
/// ends.
fn unbracket(address: &str) -> Result<&str, SpecError> {
    match address.strip_prefix('[') {
        Some(rest) => rest.strip_suffix(']').ok_or(SpecError::Address),
        None if address.contains(':') => Err(SpecError::Address),
        None => Ok(address),
    }
}

fn checked_host(host: &str) -> Result<&str, SpecError> {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b"-._:".contains(&b);
    if host.is_empty() || host.len() > 255 || !host.bytes().all(allowed) {
        return Err(SpecError::Host);
    }
    Ok(host)
}

fn number(port: &str) -> Result<u16, SpecError> {
    // `parse` alone would also take a plus sign.
    if !port.bytes().all(|b| b.is_ascii_digit()) {
        return Err(SpecError::Port);
    }
    port.parse().map_err(|_| SpecError::Port)
}

#[cfg(test)]
mod tests {
    use super::{Forward, SpecError};

    fn local(value: &str) -> Result<(String, String, u16), SpecError> {
        match Forward::parse_local(value)? {
            Forward::Local { listen, host, port } => Ok((listen.to_string(), host, port)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn reads_the_forms_of_a_local_forward() {
        for (value, listen, host) in [
            ("8080 web:80", "127.0.0.1:8080", "web"),
            ("localhost:8080 web:80", "127.0.0.1:8080", "web"),
            ("192.0.2.1:8080 web:80", "192.0.2.1:8080", "web"),
            ("*:8080 web:80", "0.0.0.0:8080", "web"),
            ("[::1]:8080 [2001:db8::1]:80", "[::1]:8080", "2001:db8::1"),
        ] {
            assert_eq!(
                local(value),
                Ok((listen.to_owned(), host.to_owned(), 80)),
                "{value}"
            );
        }
    }

    #[test]
    fn refuses_what_it_cannot_do_safely() {
        use SpecError::{Address, Form, Host, Port};
        for (value, why) in [
            ("", Form),
            ("8080", Form),
            ("8080 web:80 extra", Form),
            ("8080 web", Form),
            ("0 web:80", Port),
            ("8080 web:0", Port),
            ("+8080 web:80", Port),
            ("70000 web:80", Port),
            ("8080 web:", Port),
            ("/tmp/socket web:80", Port),
            ("8080 2001:db8::1:80", Address),
            ("::1:8080 web:80", Address),
            ("[::1:8080 web:80", Address),
            ("gateway:8080 web:80", Address),
            ("8080 %h:80", Host),
            ("8080 :80", Host),
            ("8080 we\u{1b}b:80", Host),
        ] {
            assert_eq!(local(value), Err(why), "{value:?}");
        }
    }

    #[test]
    fn a_remote_forward_listens_where_asked() {
        for (value, address, listen, exposed) in [
            ("9000 web:80", "localhost", 9000, false),
            ("127.0.0.1:0 web:80", "127.0.0.1", 0, false),
            ("*:9000 web:80", "", 9000, true),
            (":9000 web:80", "", 9000, true),
            ("192.0.2.1:9000 web:80", "192.0.2.1", 9000, true),
        ] {
            let forward = Forward::parse_remote(value).expect(value);
            assert_eq!(forward.exposed(), exposed, "{value}");
            let expected = Forward::Remote {
                address: address.to_owned(),
                listen,
                host: "web".to_owned(),
                port: 80,
            };
            assert_eq!(forward, expected, "{value}");
        }
        // The SOCKS form is not offered.
        assert_eq!(Forward::parse_remote("9000"), Err(SpecError::Form));
    }

    #[test]
    fn a_socks_proxy_stays_on_this_computer() {
        for fine in ["1080", "localhost:1080", "[::1]:1080"] {
            let forward = Forward::parse_dynamic(fine).expect(fine);
            assert!(!forward.exposed());
        }
        for open in ["*:1080", "0.0.0.0:1080", "192.0.2.1:1080", "[::]:1080"] {
            let out = Forward::parse_dynamic(open);
            assert_eq!(out, Err(SpecError::OpenProxy), "{open}");
        }
        assert_eq!(Forward::parse_dynamic("1080 x:1"), Err(SpecError::Form));
        assert!(Forward::parse_local("*:1 a:1").expect("asked").exposed());
    }
}
