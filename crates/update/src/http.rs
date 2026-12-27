//! The little of HTTPS that is needed to download a release.
//!
//! One `GET` per TLS connection, asked as HTTP/1.0 so that the body is plain
//! and has a length. The download site redirects to its file servers; only
//! `https` redirects to those hosts are followed. What arrives is checked
//! against the signature afterwards, so this is not where trust comes from.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore};

use crate::Error;

const MAX_HEADER: usize = 32 * 1024;
const MAX_REDIRECTS: usize = 5;
const CONNECT: Duration = Duration::from_secs(10);
/// The most for one file, redirects included.
const TOTAL: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Url {
    host: String,
    /// Starts with a slash; may hold a query.
    path: String,
}

impl Url {
    /// `https://host/path` on the standard port, without user or fragment.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let rest = text.strip_prefix("https://")?;
        let (host, path) = rest.split_at(rest.find('/')?);
        let host_ok = !host.is_empty()
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b));
        // Printable ASCII only: nothing that could end the request line.
        let path_ok =
            text.len() <= 8 * 1024 && path.bytes().all(|b| b.is_ascii_graphic() && b != b'#');
        (host_ok && path_ok).then(|| Url {
            host: host.to_ascii_lowercase(),
            path: path.to_owned(),
        })
    }

    pub(crate) fn join(&self, more: &str) -> Self {
        Url {
            host: self.host.clone(),
            path: format!("{}/{more}", self.path.trim_end_matches('/')),
        }
    }

    /// Where a redirect may lead: the site itself or its file servers.
    fn may_follow(&self, from: &Url) -> bool {
        self.host == from.host
            || self.host == "github.com"
            || self.host.ends_with(".githubusercontent.com")
    }
}

impl std::fmt::Display for Url {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "https://{}{}", self.host, self.path)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Body(Vec<u8>),
    Redirect(String),
}

/// TLS with the FIPS provider and certificate checking, which cannot be turned
/// off.
fn config() -> Result<Arc<ClientConfig>, Error> {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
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

/// The body at `url`, at most `limit` bytes.
pub(crate) fn get(url: Url, limit: usize) -> Result<Vec<u8>, Error> {
    let config = config()?;
    let deadline = Instant::now() + TOTAL;
    follow(url, |url| request(url, 443, &config, limit, deadline))
}

fn follow(
    mut url: Url,
    mut ask: impl FnMut(&Url) -> Result<Reply, Error>,
) -> Result<Vec<u8>, Error> {
    for _ in 0..=MAX_REDIRECTS {
        match ask(&url)? {
            Reply::Body(body) => return Ok(body),
            Reply::Redirect(to) => {
                let next = Url::parse(&to).filter(|next| next.may_follow(&url));
                url = next.ok_or(Error::Redirect)?;
            }
        }
    }
    Err(Error::Redirect)
}

/// A socket that stops at a deadline, also when bytes keep trickling in.
struct Timed {
    tcp: TcpStream,
    deadline: Instant,
}

impl Timed {
    fn remaining(&self) -> io::Result<Duration> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            Err(io::ErrorKind::TimedOut.into())
        } else {
            Ok(left)
        }
    }
}

impl Read for Timed {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.tcp.set_read_timeout(Some(self.remaining()?))?;
        self.tcp.read(buffer)
    }
}

impl Write for Timed {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.tcp.set_write_timeout(Some(self.remaining()?))?;
        self.tcp.write(buffer)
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

fn request(
    url: &Url,
    port: u16,
    config: &Arc<ClientConfig>,
    limit: usize,
    deadline: Instant,
) -> Result<Reply, Error> {
    let name = ServerName::try_from(url.host.clone()).map_err(|_| Error::Protocol)?;
    let mut tls = ClientConnection::new(Arc::clone(config), name)
        .map_err(|error| Error::Tls(error.to_string()))?;
    let mut last = Error::Unreachable(io::ErrorKind::NotFound);
    let mut tcp = None;
    for address in (url.host.as_str(), port)
        .to_socket_addrs()
        .map_err(failed)?
        .take(8)
    {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::Timeout);
        }
        match TcpStream::connect_timeout(&address, left.min(CONNECT)) {
            Ok(connected) => {
                tcp = Some(connected);
                break;
            }
            Err(error) => last = failed(error),
        }
    }
    let mut socket = Timed {
        tcp: tcp.ok_or(last)?,
        deadline,
    };
    let mut stream = rustls::Stream::new(&mut tls, &mut socket);
    // Nothing about the user or the running version is sent.
    let request = format!(
        "GET {} HTTP/1.0\r\nHost: {}\r\nUser-Agent: ssh-manager\r\nAccept: */*\r\n\r\n",
        url.path, url.host
    );
    stream.write_all(request.as_bytes()).map_err(failed)?;
    stream.flush().map_err(failed)?;
    response(&mut stream, limit)
}

/// Read one answer. Anything unexpected is an error.
fn response(stream: &mut impl Read, limit: usize) -> Result<Reply, Error> {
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
    let head = std::str::from_utf8(&data[..end]).map_err(|_| Error::Protocol)?;
    let mut lines = head.split("\r\n");
    let mut status = lines.next().unwrap_or_default().split(' ');
    if !status.next().is_some_and(|v| v.starts_with("HTTP/1.")) {
        return Err(Error::Protocol);
    }
    let code: u16 = status
        .next()
        .and_then(|c| c.parse().ok())
        .ok_or(Error::Protocol)?;
    let redirect = matches!(code, 301 | 302 | 303 | 307 | 308);
    if code != 200 && !redirect {
        return Err(Error::Status(code));
    }
    let (mut length, mut location) = (None, None);
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(Error::Protocol)?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("location") {
            if location.replace(value.to_owned()).is_some() {
                return Err(Error::Protocol);
            }
        } else if redirect {
            // The body of a redirect is not read.
        } else if name.eq_ignore_ascii_case("content-length") {
            if !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Error::Protocol);
            }
            let value: usize = value.parse().map_err(|_| Error::TooLarge)?;
            if value > limit {
                return Err(Error::TooLarge);
            }
            if length.replace(value).is_some_and(|l| l != value) {
                return Err(Error::Protocol);
            }
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            || name.eq_ignore_ascii_case("content-encoding")
        {
            return Err(Error::Protocol);
        }
    }
    if redirect {
        return location.map(Reply::Redirect).ok_or(Error::Protocol);
    }
    let mut body = data.split_off(end + 4);
    loop {
        // A length above the limit was refused already.
        if let Some(length) = length
            && body.len() >= length
        {
            body.truncate(length);
            return Ok(Reply::Body(body));
        }
        if body.len() > limit {
            return Err(Error::TooLarge);
        }
        match stream.read(&mut chunk).map_err(failed)? {
            0 if length.is_none() => return Ok(Reply::Body(body)),
            0 => return Err(Error::Protocol),
            n => body.extend_from_slice(&chunk[..n]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_addresses() {
        assert!(Url::parse("https://example.com/a?b=1&c=%2F").is_some());
        for bad in [
            "http://example.com/a",
            "HTTPS://example.com/a",
            "file:///etc/passwd",
            "//example.com/a",
            "/a",
            "https://example.com",
            "https://user@example.com/a",
            "https://example.com:8443/a",
            "https://example.com/a b",
            "https://example.com/a\r\nX: y",
            "https://example.com/a#b",
        ] {
            assert_eq!(Url::parse(bad), None, "{bad:?}");
        }
    }

    fn redirected(to: &str) -> Result<Vec<u8>, Error> {
        let start = Url::parse("https://github.com/o/r").unwrap();
        let mut first = true;
        follow(start, |url| {
            Ok(if std::mem::take(&mut first) {
                Reply::Redirect(to.to_owned())
            } else {
                Reply::Body(url.to_string().into_bytes())
            })
        })
    }

    #[test]
    fn redirects_stay_on_the_site_and_on_https() {
        for good in [
            "https://github.com/o/r/releases",
            "https://files.githubusercontent.com/x?sig=a%3D",
        ] {
            assert_eq!(redirected(good).unwrap(), good.as_bytes());
        }
        for bad in [
            "http://github.com/x",
            "https://example.com/x",
            "https://githubusercontent.com.example.com/x",
            "https://evilgithubusercontent.com/x",
            "/relative",
        ] {
            assert_eq!(redirected(bad), Err(Error::Redirect), "{bad}");
        }
        let start = Url::parse("https://github.com/a").unwrap();
        let again = |_: &Url| Ok(Reply::Redirect("https://github.com/a".to_owned()));
        assert_eq!(follow(start, again), Err(Error::Redirect));
    }

    fn answer(text: &[u8]) -> Result<Reply, Error> {
        response(&mut { text }, 4)
    }

    #[test]
    fn answers() {
        assert_eq!(
            answer(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi and more"),
            Ok(Reply::Body(b"hi".to_vec()))
        );
        assert_eq!(
            answer(b"HTTP/1.1 302 Found\r\nContent-Length: 999\r\nLocation: https://a/b\r\n\r\n"),
            Ok(Reply::Redirect("https://a/b".to_owned()))
        );
        for (text, error) in [
            (&b""[..], Error::Protocol),
            (b"SSH-2.0-x\r\n\r\n", Error::Protocol),
            (b"HTTP/1.1 302 Found\r\n\r\n", Error::Protocol),
            (
                b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nhi",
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
                b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n",
                Error::TooLarge,
            ),
            (b"HTTP/1.1 200 OK\r\n\r\nfive!", Error::TooLarge),
            (b"HTTP/1.1 404 Not Found\r\n\r\n", Error::Status(404)),
        ] {
            assert_eq!(
                answer(text),
                Err(error),
                "{:?}",
                String::from_utf8_lossy(text)
            );
        }
        let head = io::Cursor::new(b"HTTP/1.1 200 OK\r\n").chain(io::repeat(b'a'));
        assert_eq!(response(&mut { head }, 4), Err(Error::TooLarge));
    }

    #[test]
    fn a_server_without_tls_gets_nothing_but_the_hello() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            let mut hello = [0; 512];
            let n = client.read(&mut hello).unwrap();
            client
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi")
                .unwrap();
            // Closing with bytes unread would reset the connection on Windows.
            let _ = client.read_to_end(&mut Vec::new());
            hello[..n].to_vec()
        });
        let url = Url::parse("https://localhost/a").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let result = request(&url, port, &config().unwrap(), 4, deadline);
        assert!(matches!(result, Err(Error::Tls(_))), "{result:?}");
        // A TLS handshake record, not a request in the clear.
        assert_eq!(server.join().unwrap()[0], 0x16);
    }

    /// Needs the internet, so not part of the normal tests:
    /// `UPDATE_TEST_URL=https://github.com/.../file cargo test -p update -- --ignored`
    #[test]
    #[ignore = "needs the internet"]
    fn downloads_from_the_real_site() {
        let url = std::env::var("UPDATE_TEST_URL").expect("UPDATE_TEST_URL");
        let body = get(Url::parse(&url).unwrap(), 64 * 1024 * 1024).unwrap();
        println!("{} bytes", body.len());
        assert!(!body.is_empty());
    }
}
