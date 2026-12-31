//! The little of HTTP that is needed: one `GET` per TLS connection.
//!
//! Requests are HTTP/1.0, so that the server answers with a plain body (no
//! chunks) and closes. That leaves very little to parse.

use std::io::{self, Read, Write};
use std::net::{Ipv6Addr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore};
use zeroize::Zeroizing;

use crate::{Error, Stop};

const MAX_HEADER: usize = 32 * 1024;
const MAX_BODY: usize = 8 * 1024 * 1024;
/// The most for connecting to one address, and for one request.
const CONNECT: Duration = Duration::from_secs(10);
const REQUEST: Duration = Duration::from_secs(60);
/// The longest wait before the clock and the stop are looked at again.
const LOOK: Duration = Duration::from_millis(50);

fn stopped() -> io::Error {
    // Not `Interrupted`: that one is tried again by those who write.
    io::ErrorKind::ConnectionAborted.into()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Url {
    /// Without brackets.
    host: String,
    port: u16,
    /// Empty, or starting with a slash and not ending with one.
    prefix: String,
}

impl Url {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let (scheme, rest) = text.trim().split_once("://")?;
        if !scheme.eq_ignore_ascii_case("https") || rest.len() > 1024 {
            return None;
        }
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
            let (host, after) = bracketed.split_once(']')?;
            host.parse::<Ipv6Addr>().ok()?;
            match after {
                "" => (host, None),
                _ => (host, Some(after.strip_prefix(':')?)),
            }
        } else {
            let (host, port) = match authority.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            };
            let plain = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
            if host.is_empty() || !host.bytes().all(plain) {
                return None;
            }
            (host, port)
        };
        let port = match port {
            Some(port) => port.parse().ok().filter(|&p| p != 0)?,
            None => 443,
        };
        if !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._~-/".contains(&b))
        {
            return None;
        }
        let prefix = path.trim_end_matches('/');
        // Someone may paste the address of the API itself.
        let prefix = prefix.strip_suffix("/api").unwrap_or(prefix);
        Some(Self {
            host: host.to_owned(),
            port,
            prefix: prefix.to_owned(),
        })
    }

    fn authority(&self) -> String {
        let port = self.port;
        if self.host.contains(':') {
            format!("[{}]:{port}", self.host)
        } else {
            format!("{}:{port}", self.host)
        }
    }
}

/// TLS with the FIPS provider and certificate checking, which cannot be turned
/// off.
pub(crate) fn config(extra: &[CertificateDer<'static>]) -> Result<Arc<ClientConfig>, Error> {
    let mut roots = RootCertStore::empty();
    // A broken certificate in the system store must not disable the rest.
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    for certificate in extra {
        roots
            .add(certificate.clone())
            .map_err(|_| Error::Certificate)?;
    }
    let provider = Arc::new(rustls::crypto::default_fips_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| Error::Tls(error.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    if !config.fips() {
        return Err(Error::Tls("the FIPS module is not active".to_owned()));
    }
    Ok(Arc::new(config))
}

/// A socket that stops at a deadline, also when bytes keep trickling in, and
/// when nobody waits for the answer any more. It does not block, so that both
/// are seen on every system.
struct Timed {
    tcp: TcpStream,
    deadline: Instant,
    stop: Stop,
}

impl Timed {
    fn wait<T>(&mut self, mut io: impl FnMut(&mut TcpStream) -> io::Result<T>) -> io::Result<T> {
        let mut pause = Duration::from_millis(1);
        loop {
            if self.stop.stopped() {
                return Err(stopped());
            }
            let left = self.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match io(&mut self.tcp) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(pause.min(left));
                    pause = (pause * 2).min(LOOK);
                }
                done => return done,
            }
        }
    }
}

impl Read for Timed {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.wait(|tcp| tcp.read(buffer))
    }
}

impl Write for Timed {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.wait(|tcp| tcp.write(buffer))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

fn failed(error: io::Error) -> Error {
    if let Some(tls) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
    {
        return Error::Tls(match tls {
            rustls::Error::InvalidCertificate(_) => "the certificate is not trusted".to_owned(),
            _ => "TLS error".to_owned(),
        });
    }
    match error.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Error::Timeout,
        kind => Error::Unreachable(kind),
    }
}

fn connect(url: &Url, deadline: Instant, stop: &Stop) -> Result<TcpStream, Error> {
    let addresses = (url.host.as_str(), url.port)
        .to_socket_addrs()
        .map_err(failed)?;
    let mut last = Error::Unreachable(io::ErrorKind::NotFound);
    for address in addresses.take(8) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::Timeout);
        }
        if stop.stopped() {
            return Err(failed(stopped()));
        }
        match TcpStream::connect_timeout(&address, left.min(CONNECT)) {
            Ok(tcp) => return Ok(tcp),
            Err(error) => last = failed(error),
        }
    }
    Err(last)
}

/// The body of a `GET` that answered 200.
/// A file on a web server: the address up to the path, and the path as it is
/// to be asked for, with its `%` escapes.
pub(crate) fn file(text: &str) -> Option<(Url, String)> {
    let (scheme, rest) = text.trim().split_once("://")?;
    let (authority, path) = rest.split_at(rest.find('/')?);
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"._~-/%+,=@()".contains(&b);
    if path.len() < 2 || path.len() > 1024 || !path.bytes().all(plain) {
        return None;
    }
    let url = Url::parse(&format!("{scheme}://{authority}"))?;
    Some((url, path.to_owned()))
}

pub(crate) fn get(
    url: &Url,
    target: &str,
    authorization: &str,
    config: &Arc<ClientConfig>,
    deadline: Instant,
    stop: &Stop,
) -> Result<Vec<u8>, Error> {
    let deadline = Instant::now()
        .checked_add(REQUEST)
        .map_or(deadline, |d| d.min(deadline));
    let name = ServerName::try_from(url.host.clone()).map_err(|_| Error::Address)?;
    let mut tls = ClientConnection::new(Arc::clone(config), name)
        .map_err(|error| Error::Tls(error.to_string()))?;
    let tcp = connect(url, deadline, stop)?;
    tcp.set_nonblocking(true).map_err(failed)?;
    let mut socket = Timed {
        tcp,
        deadline,
        stop: stop.clone(),
    };
    let mut stream = rustls::Stream::new(&mut tls, &mut socket);

    let parts = [
        "GET ",
        &url.prefix,
        target,
        " HTTP/1.0\r\nHost: ",
        &url.authority(),
        "\r\nAccept: application/json, */*\r\nUser-Agent: ssh-manager\r\n",
        // A server without a password gets none.
        if authorization.is_empty() {
            ""
        } else {
            "Authorization: "
        },
        authorization,
        if authorization.is_empty() { "" } else { "\r\n" },
        "\r\n",
    ];
    let mut request = Zeroizing::new(String::with_capacity(parts.iter().map(|p| p.len()).sum()));
    parts.iter().for_each(|part| request.push_str(part));
    stream.write_all(request.as_bytes()).map_err(failed)?;
    stream.flush().map_err(failed)?;
    response(&mut stream)
}

/// Read one answer. Anything unexpected is an error.
fn response(stream: &mut impl Read) -> Result<Vec<u8>, Error> {
    let mut data = Vec::new();
    let mut chunk = [0; 16 * 1024];
    let end = loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if data.len() > MAX_HEADER {
            return Err(Error::TooLarge);
        }
        match stream.read(&mut chunk).map_err(failed)? {
            0 => return Err(Error::Protocol),
            n => data.extend_from_slice(&chunk[..n]),
        }
    };
    if end > MAX_HEADER {
        return Err(Error::TooLarge);
    }
    let length = head(&data[..end])?;
    let mut body = data.split_off(end + 4);
    loop {
        if body.len() > MAX_BODY {
            return Err(Error::TooLarge);
        }
        if let Some(length) = length
            && body.len() >= length
        {
            body.truncate(length);
            return Ok(body);
        }
        // Without a length the end is the close of TLS; a connection that is
        // merely cut gives an error here.
        match stream.read(&mut chunk).map_err(failed)? {
            0 if length.is_none() => return Ok(body),
            0 => return Err(Error::Protocol),
            n => body.extend_from_slice(&chunk[..n]),
        }
    }
}

/// Check the status and headers; returns the length of the body if given.
fn head(head: &[u8]) -> Result<Option<usize>, Error> {
    let head = std::str::from_utf8(head).map_err(|_| Error::Protocol)?;
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap_or_default();
    let mut words = status.split(' ');
    if !words.next().is_some_and(|v| v.starts_with("HTTP/1.")) {
        return Err(Error::Protocol);
    }
    let code: u16 = words
        .next()
        .and_then(|c| c.parse().ok())
        .ok_or(Error::Protocol)?;
    match code {
        200 => {}
        401 | 403 => return Err(Error::Denied),
        300..=399 => return Err(Error::Redirect),
        _ => return Err(Error::Status(code)),
    }
    let mut length = None;
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(Error::Protocol)?;
        if name.eq_ignore_ascii_case("content-length") {
            let value = value.trim();
            if !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Error::Protocol);
            }
            let value: usize = value.parse().map_err(|_| Error::TooLarge)?;
            if value > MAX_BODY {
                return Err(Error::TooLarge);
            }
            if length.replace(value).is_some_and(|l| l != value) {
                return Err(Error::Protocol);
            }
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            || name.eq_ignore_ascii_case("content-encoding")
        {
            // Not asked for.
            return Err(Error::Protocol);
        }
    }
    Ok(length)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let url = |text| Url::parse(text).map(|u| (u.authority(), u.prefix));
        let ok = |a: &str, p: &str| Some((a.to_owned(), p.to_owned()));
        assert_eq!(
            url("https://netbox.example.com"),
            ok("netbox.example.com:443", "")
        );
        assert_eq!(
            url("HTTPS://192.0.2.1:8443/nb/api/"),
            ok("192.0.2.1:8443", "/nb")
        );
        assert_eq!(
            url("https://[2001:db8::1]:8443"),
            ok("[2001:db8::1]:8443", "")
        );
        for bad in [
            "http://netbox.example.com",
            "http://localhost",
            "netbox.example.com",
            "https://",
            "https://user@netbox.example.com",
            "https://netbox.example.com:0",
            "https://netbox.example.com:x",
            "https://netbox.example.com/?a=1",
            "https://netbox.example.com/a b",
            "https://netbox.example.com/\r\nX: y",
            "https://[2001:db8::1",
        ] {
            assert_eq!(Url::parse(bad), None, "{bad:?}");
        }
    }

    fn answer(text: &[u8]) -> Result<Vec<u8>, Error> {
        response(&mut { text })
    }

    #[test]
    fn answers() {
        let ok = |t: &[u8]| answer(t).unwrap();
        assert_eq!(
            ok(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi and more"),
            b"hi"
        );
        assert_eq!(ok(b"HTTP/1.0 200 OK\r\n\r\nhi"), b"hi");
        for (text, error) in [
            (&b""[..], Error::Protocol),
            (b"SSH-2.0-x\r\n\r\n", Error::Protocol),
            (b"HTTP/1.1 nope\r\n\r\n", Error::Protocol),
            (
                b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhi",
                Error::Protocol,
            ),
            (
                b"HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\n",
                Error::Protocol,
            ),
            (
                b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nhi",
                Error::Protocol,
            ),
            (
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
                Error::Protocol,
            ),
            (
                b"HTTP/1.1 200 OK\r\nContent-Length: 99999999999\r\n\r\n",
                Error::TooLarge,
            ),
            (
                b"HTTP/1.1 302 Found\r\nLocation: https://example.org/\r\n\r\n",
                Error::Redirect,
            ),
            (b"HTTP/1.1 401 Unauthorized\r\n\r\n", Error::Denied),
            (b"HTTP/1.1 500 Oops\r\n\r\n", Error::Status(500)),
        ] {
            assert_eq!(
                answer(text),
                Err(error),
                "{:?}",
                String::from_utf8_lossy(text)
            );
        }
    }

    #[test]
    fn endless_headers_and_bodies_stop() {
        let head = io::Cursor::new(b"HTTP/1.1 200 OK\r\n").chain(io::repeat(b'a'));
        assert_eq!(response(&mut { head }), Err(Error::TooLarge));
        let body = io::Cursor::new(b"HTTP/1.1 200 OK\r\n\r\n").chain(io::repeat(b'a'));
        assert_eq!(response(&mut { body }), Err(Error::TooLarge));
    }
}
