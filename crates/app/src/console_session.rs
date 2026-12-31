//! Sessions that are not SSH: `telnet://host[:port]` and `serial:port[@speed]`
//! written where a host name goes.

use std::path::PathBuf;
use std::time::Duration;

use console::serial::{self, Settings};
use console::telnet;
use tokio::sync::{mpsc, watch};

use crate::backlog::Backlog;
use crate::lang::{Texts, fill};
use crate::resolve::{self, Environment};
use crate::session::{Event, Report};

#[derive(Debug, Eq, PartialEq)]
pub enum Address {
    Telnet { host: String, port: u16 },
    Serial { port: PathBuf, speed: u32 },
}

/// `None` for anything that is an SSH destination.
pub fn address(text: &str) -> Option<Address> {
    if let Some(rest) = text.strip_prefix("telnet://") {
        let rest = rest.trim_end_matches('/');
        // An IPv6 address is written in brackets.
        let (host, port) = match rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            Some((host, after)) => (host, after.strip_prefix(':')),
            None => match rest.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (rest, None),
            },
        };
        let port = match port {
            Some(port) => port.parse().ok().filter(|&p| p != 0)?,
            None => 23,
        };
        return (!host.is_empty()).then(|| Address::Telnet {
            host: host.to_owned(),
            port,
        });
    }
    let rest = text.strip_prefix("serial:")?;
    let (port, speed) = match rest.rsplit_once('@') {
        Some((port, speed)) => (port, speed.parse().ok()?),
        None => (rest, Settings::default().speed),
    };
    (!port.is_empty()).then(|| Address::Serial {
        port: port.into(),
        speed,
    })
}

/// A typed `telnet://` or `serial:` destination, with the scheme in lower case.
/// `None` when the text names neither; `Some(None)` when it does but cannot be
/// used, such as with a user name, which neither has.
pub(crate) fn destination(text: &str) -> Option<Option<String>> {
    let lower = text.to_ascii_lowercase();
    let Some(scheme) = ["telnet:", "serial:"]
        .into_iter()
        .find(|scheme| lower.starts_with(scheme))
    else {
        let named = ["telnet://", "@telnet:", "@serial:"];
        return named.iter().any(|n| lower.contains(n)).then_some(None);
    };
    let written = format!("{scheme}{}", &text[scheme.len()..]);
    let usable = match address(&written) {
        Some(Address::Telnet { host, .. }) => !host.contains('@') && !host.starts_with('-'),
        Some(Address::Serial { .. }) => true,
        None => false,
    };
    Some(usable.then_some(written))
}

pub(crate) async fn run(
    address: Address,
    environment: &Environment,
    mut size: watch::Receiver<(u32, u32)>,
    input: mpsc::UnboundedReceiver<Vec<u8>>,
    mut breaks: mpsc::UnboundedReceiver<()>,
    report: Report,
) -> Result<(), String> {
    let texts = environment.language.texts();
    match address {
        Address::Telnet { host, port } => {
            // Everything goes over the line readable, so only on purpose.
            if !resolve::excepted(environment, &host, "") {
                return Err(fill(texts.telnet_needs_exception, &[&printable(&host)]));
            }
            let (columns, rows) = *size.borrow_and_update();
            let (mut reader, writer) = telnet::connect(&host, port, columns, rows)
                .await
                .map_err(|error| failed(&host, &error, texts))?;
            let mut input = Backlog::new(input);
            let sending = tokio::spawn(async move {
                loop {
                    let sent = tokio::select! {
                        bytes = input.recv() => match bytes {
                            Some(bytes) => writer.write(&bytes).await,
                            None => break,
                        },
                        changed = size.changed() => {
                            if changed.is_err() {
                                break;
                            }
                            let (columns, rows) = *size.borrow_and_update();
                            writer.resize(columns, rows).await
                        }
                    };
                    if sent.is_err() {
                        break;
                    }
                }
            });
            loop {
                let output = tokio::select! {
                    output = reader.read() => output,
                    () = report.closed() => break,
                };
                let Some(output) = output else { break };
                if !report.send(Event::Output(output)).await {
                    break;
                }
            }
            sending.abort();
        }
        Address::Serial { port, speed } => {
            let settings = Settings {
                speed,
                ..Settings::default()
            };
            let name = port.display().to_string();
            let (mut reader, writer) =
                serial::open(&port, &settings).map_err(|error| failed(&name, &error, texts))?;
            let mut input = Backlog::new(input);
            let sending = tokio::spawn(async move {
                loop {
                    let sent = tokio::select! {
                        bytes = input.recv() => match bytes {
                            Some(bytes) => writer.write(&bytes).await,
                            None => break,
                        },
                        Some(()) = breaks.recv() => {
                            writer.send_break(Duration::from_millis(300)).await
                        }
                    };
                    if sent.is_err() {
                        break;
                    }
                }
            });
            loop {
                let output = tokio::select! {
                    output = reader.read() => output,
                    () = report.closed() => break,
                };
                let Some(output) = output else { break };
                if !report.send(Event::Output(output)).await {
                    break;
                }
            }
            sending.abort();
        }
    }
    Ok(())
}

fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

fn failed(what: &str, error: &std::io::Error, texts: &Texts) -> String {
    let why = fill(texts.connection_failed, &[&error.to_string()]);
    format!("{}: {why}", printable(what))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let telnet = |host: &str, port| {
            Some(Address::Telnet {
                host: host.to_owned(),
                port,
            })
        };
        assert_eq!(
            address("telnet://sw.example.com"),
            telnet("sw.example.com", 23)
        );
        assert_eq!(address("telnet://sw:2007/"), telnet("sw", 2007));
        assert_eq!(
            address("telnet://[2001:db8::1]:99"),
            telnet("2001:db8::1", 99)
        );
        assert_eq!(
            address("serial:/dev/ttyUSB0@115200"),
            Some(Address::Serial {
                port: "/dev/ttyUSB0".into(),
                speed: 115_200
            })
        );
        for other in [
            "host",
            "telnet://",
            "telnet://h:0",
            "serial:",
            "serial:a@fast",
        ] {
            assert_eq!(address(other), None, "{other}");
        }
    }
}
