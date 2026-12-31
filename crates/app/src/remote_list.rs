//! A shared list on a server: over SFTP, with the keys and known host keys of
//! this program, or over HTTPS, which covers WebDAV. It is only ever read.

use std::time::Duration;

use sync::{Error, List};
use tokio::sync::{mpsc, oneshot};

use crate::cli::Target;
use crate::resolve::Environment;
use crate::session::{Report, connect_chain};

/// The longest one fetch over SSH may take.
const TIMEOUT: Duration = Duration::from_secs(60);

pub enum Failure {
    List(Error),
    /// The connection, or the way to the file over it.
    Connection(String),
}

/// Whether this names a file on a server.
pub fn is_remote(address: &str) -> bool {
    address.starts_with("sftp://") || address.starts_with("https://")
}

/// Where an `sftp://[user@]host[:port]/path` points.
fn sftp_address(address: &str) -> Option<(Target, String)> {
    let rest = address.strip_prefix("sftp://")?;
    let (authority, path) = rest.split_at(rest.find('/')?);
    let (user, host) = match authority.rsplit_once('@') {
        Some((user, host)) => (Some(user), host),
        None => (None, authority),
    };
    let (host, port) = match host.strip_prefix('[') {
        Some(bracketed) => {
            let (host, after) = bracketed.split_once(']')?;
            (host, after.strip_prefix(':'))
        }
        None => match host.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (host, None),
        },
    };
    let port = match port {
        Some(port) => Some(port.parse().ok().filter(|&p| p != 0)?),
        None => None,
    };
    // Nothing that could be read as an option or cut a line.
    let odd = |text: &str| text.starts_with('-') || text.chars().any(char::is_control);
    if host.is_empty()
        || odd(host)
        || user.is_some_and(|u| u.is_empty() || u.contains(':') || odd(u))
        || path.len() < 2
    {
        return None;
    }
    let target = Target {
        host: host.to_owned(),
        user: user.map(str::to_owned),
        port,
        ..Target::default()
    };
    Some((target, path.to_owned()))
}

/// Read the list over SFTP. Every question, such as one for a password or an
/// unknown host key, is answered with no.
pub fn over_sftp(
    address: &str,
    environment: &Environment,
    stop: oneshot::Receiver<()>,
) -> Result<List, Failure> {
    let (target, path) = sftp_address(address)
        .ok_or_else(|| Failure::Connection("sftp://user@host/path".to_owned()))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Failure::List(error.into()))?;
    let work = async {
        let (events, mut asked) = mpsc::channel(8);
        tokio::spawn(async move { while asked.recv().await.is_some() {} });
        let mut chain = connect_chain(&target, environment, &Report::new(events))
            .await
            .map_err(Failure::Connection)?;
        let failed = |error: transfer::Error| Failure::Connection(format!("{error:?}"));
        let connection = chain.last().ok_or(Failure::Connection(String::new()))?;
        let sftp = transfer::Sftp::open(connection).await.map_err(failed)?;
        let content = sftp.read_small(path.as_bytes(), sync::MAX_BYTES).await;
        drop(sftp);
        while let Some(connection) = chain.pop() {
            let _ = connection.close().await;
        }
        content.map_err(failed)
    };
    let content = runtime.block_on(async {
        tokio::select! {
            content = tokio::time::timeout(TIMEOUT, work) => Some(content),
            // The window was closed, locked or wiped: nobody waits any more.
            _ = stop => None,
        }
    });
    runtime.shutdown_background();
    let content = content
        .ok_or_else(|| Failure::Connection(String::new()))?
        .map_err(|_| Failure::List(std::io::Error::from(std::io::ErrorKind::TimedOut).into()))??;
    List::from_toml(&content).map_err(Failure::List)
}

/// Read the list from a web server; a user in the address is sent with the
/// password.
pub fn over_https(address: &str, password: &str, stop: &netbox::Stop) -> Result<List, Failure> {
    let (user, address) = split_user(address);
    let content = netbox::get_file(&address, user.as_deref(), password, stop)
        .map_err(|error| Failure::Connection(format!("{error:?}")))?;
    List::from_toml(&content).map_err(Failure::List)
}

/// `https://user@host/path` in its two parts.
fn split_user(address: &str) -> (Option<String>, String) {
    let rest = address.strip_prefix("https://").unwrap_or(address);
    let authority = &rest[..rest.find('/').unwrap_or(rest.len())];
    match authority.rfind('@') {
        Some(at) => (
            Some(authority[..at].to_owned()),
            format!("https://{}", &rest[at + 1..]),
        ),
        None => (None, address.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_taken_apart() {
        let (target, path) = sftp_address("sftp://ann@files:2222/srv/hosts.toml").expect("parses");
        assert_eq!(
            (target.host.as_str(), target.user.as_deref(), target.port),
            ("files", Some("ann"), Some(2222))
        );
        assert_eq!(path, "/srv/hosts.toml");
        let (target, _) = sftp_address("sftp://[2001:db8::1]/a").expect("parses");
        assert_eq!(target.host, "2001:db8::1");
        for wrong in [
            "sftp://host",
            "sftp:///a",
            "sftp://-x/a",
            "sftp://@host/a",
            "sftp://h:0/a",
            // A password here would be sent as the user name.
            "sftp://ann:secret@host/a",
        ] {
            assert!(sftp_address(wrong).is_none(), "{wrong}");
        }
        assert_eq!(
            split_user("https://ann@example.com@files/dav/h.toml"),
            (
                Some("ann@example.com".to_owned()),
                "https://files/dav/h.toml".to_owned()
            )
        );
        assert_eq!(split_user("https://files/a@b").0, None);
    }
}
