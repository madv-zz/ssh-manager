//! The command line.

use std::path::PathBuf;

pub const USAGE: &str = "usage: ssh-manager
       ssh-manager connect [USER@]HOST [-p PORT] [-i KEYFILE]
       ssh-manager show FILE
       ssh-manager --destroy
       ssh-manager --version";

#[derive(Debug, Eq, PartialEq)]
pub enum Command {
    Version,
    /// Wipe all, after typing a phrase.
    Destroy,
    /// An empty window.
    Open,
    /// Show recorded terminal output.
    Show(PathBuf),
    Connect(Target),
}

/// What was asked for; the rest comes from the SSH configuration.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Target {
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub key: Option<PathBuf>,
    /// Set for a host from a shared list or NetBox.
    pub listed: Option<Listed>,
}

/// What a list says about reaching a host. Other people wrote it: it is never
/// more than a name, and allows nothing by itself.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Listed {
    /// As `ProxyJump`; replaces the jump host or command of the SSH
    /// configuration for this host.
    pub jump: Option<String>,
    /// Old algorithms the host needs; only used with an exception.
    pub allow_old: Vec<String>,
}

pub fn parse(args: &[String]) -> Option<Command> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] => Some(Command::Open),
        ["--version"] => Some(Command::Version),
        ["--destroy"] => Some(Command::Destroy),
        ["show", file] => Some(Command::Show(file.into())),
        ["connect", destination, options @ ..] => connect(destination, options),
        _ => None,
    }
}

fn connect(destination: &str, options: &[&str]) -> Option<Command> {
    let mut target = destination_of(destination)?;
    let mut options = options.iter();
    while let Some(&option) = options.next() {
        match (option, options.next()) {
            ("-p", Some(value)) => target.port = Some(value.parse().ok().filter(|&p| p != 0)?),
            ("-i", Some(value)) => target.key = Some(PathBuf::from(value)),
            _ => return None,
        }
    }
    Some(Command::Connect(target))
}

/// `[user@]host`; for a screen also `vnc://`, `vnc+direct://` and `rdp://`,
/// with the user before or after the scheme; `telnet://` and `serial:` without
/// a user.
pub fn destination_of(text: &str) -> Option<Target> {
    if let Some(screen) = crate::remote::destination(text) {
        return screen;
    }
    if let Some(line) = crate::console_session::destination(text) {
        return line.map(|host| Target {
            host,
            ..Target::default()
        });
    }
    let (user, host) = match text.rsplit_once('@') {
        Some((user, host)) if !user.is_empty() => (Some(user.to_owned()), host),
        Some(_) => return None,
        None => (None, text),
    };
    // A leading dash would be read as an option by programs we pass it to.
    if host.is_empty() || host.starts_with('-') {
        return None;
    }
    let (host, port) = with_port(host)?;
    Some(Target {
        host: host.to_owned(),
        user,
        port,
        ..Target::default()
    })
}

/// `host:port` and `[address]:port`. An IPv6 address without brackets has more
/// colons and stays whole. None for a port that is not one.
fn with_port(text: &str) -> Option<(&str, Option<u16>)> {
    let (host, port) = match text.strip_prefix('[').and_then(|t| t.split_once(']')) {
        Some((host, "")) => (host, None),
        Some((host, rest)) => (host, Some(rest.strip_prefix(':')?)),
        None => match text.split_once(':') {
            Some((host, port)) if !port.contains(':') => (host, Some(port)),
            _ => (text, None),
        },
    };
    let port = match port {
        Some(port) => Some(port.parse().ok().filter(|&port| port > 0)?),
        None => None,
    };
    (!host.is_empty() && !host.starts_with('-')).then_some((host, port))
}

#[cfg(test)]
mod port_tests {
    use super::destination_of;

    fn parsed(text: &str) -> Option<(String, Option<u16>)> {
        destination_of(text).map(|target| (target.host, target.port))
    }

    #[test]
    fn a_port_may_follow_the_host() {
        let some = |host: &str, port| Some((host.to_owned(), port));
        assert_eq!(parsed("admin@sw1:2222"), some("sw1", Some(2222)));
        assert_eq!(parsed("[2001:db8::1]:22"), some("2001:db8::1", Some(22)));
        assert_eq!(parsed("2001:db8::1"), some("2001:db8::1", None));
        assert_eq!(parsed("sw1"), some("sw1", None));
        for wrong in ["sw1:", "sw1:0", "sw1:ssh", "sw1:70000", ":22", "[]:22"] {
            assert_eq!(parsed(wrong), None, "{wrong}");
        }
    }
}
