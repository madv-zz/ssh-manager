//! The X server on this computer: where it listens and its cookie.
//!
//! Only a local server is used. X11 has no encryption of its own, so a
//! display on another computer is refused.

use std::path::{Path, PathBuf};

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

use super::setup::{COOKIE, PROTOCOL};

/// TCP port of display 0.
const TCP_BASE: u16 = 6000;
/// An `.Xauthority` file holds a few short entries.
const MAX_AUTHORITY: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Address {
    Socket(PathBuf),
    /// On the loopback interface.
    Tcp(u16),
}

/// A display of an X server on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    address: Address,
    number: u16,
    screen: u32,
}

impl Display {
    /// Read a `DISPLAY` value such as `:0` or `localhost:10.0`.
    pub fn parse(value: &str) -> Option<Self> {
        let (host, rest) = value.rsplit_once(':')?;
        let (number, screen) = rest.split_once('.').unwrap_or((rest, "0"));
        let number: u16 = digits(number)?.parse().ok()?;
        let screen = digits(screen)?.parse().ok()?;
        let port = TCP_BASE.checked_add(number)?;
        let address = match host {
            "" | "unix" if cfg!(unix) => {
                Address::Socket(format!("/tmp/.X11-unix/X{number}").into())
            }
            "" | "unix" | "localhost" | "127.0.0.1" => Address::Tcp(port),
            _ => return None,
        };
        Some(Self {
            address,
            number,
            screen,
        })
    }

    /// A server listening on this Unix socket.
    pub fn socket(path: impl Into<PathBuf>) -> Self {
        Self {
            address: Address::Socket(path.into()),
            number: 0,
            screen: 0,
        }
    }

    /// The display number.
    pub fn number(&self) -> u16 {
        self.number
    }

    pub(super) fn screen(&self) -> u32 {
        self.screen
    }

    pub(super) async fn connect(&self) -> std::io::Result<Box<dyn Stream>> {
        match &self.address {
            #[cfg(unix)]
            Address::Socket(path) => Ok(Box::new(tokio::net::UnixStream::connect(path).await?)),
            #[cfg(not(unix))]
            Address::Socket(_) => Err(std::io::ErrorKind::Unsupported.into()),
            Address::Tcp(port) => Ok(Box::new(
                TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, *port)).await?,
            )),
        }
    }
}

fn digits(text: &str) -> Option<&str> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())).then_some(text)
}

pub(super) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// The real `MIT-MAGIC-COOKIE-1` of the local server. It is only ever written
/// to that server.
pub struct Cookie(pub(super) Zeroizing<[u8; COOKIE]>);

impl std::fmt::Debug for Cookie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cookie(..)")
    }
}

impl From<[u8; COOKIE]> for Cookie {
    fn from(bytes: [u8; COOKIE]) -> Self {
        Self(Zeroizing::new(bytes))
    }
}

impl Cookie {
    /// The cookie for display `number` on the computer named `host`, out of
    /// the contents of an `.Xauthority` file. A damaged file gives `None`.
    pub fn from_authority(mut file: &[u8], number: u16, host: &str) -> Option<Self> {
        const LOCAL: u16 = 256;
        const WILD: u16 = 0xffff;
        let number = number.to_string();
        loop {
            let (family, rest) = file.split_first_chunk::<2>()?;
            file = rest;
            let family = u16::from_be_bytes(*family);
            let address = field(&mut file)?;
            let display = field(&mut file)?;
            let name = field(&mut file)?;
            let data = field(&mut file)?;
            if (family == WILD || family == LOCAL && address == host.as_bytes())
                && (display.is_empty() || display == number.as_bytes())
                && name == PROTOCOL.as_bytes()
                && let Ok(cookie) = <[u8; COOKIE]>::try_from(data)
            {
                return Some(cookie.into());
            }
        }
    }
}

/// A length of two bytes and that many bytes.
fn field<'a>(file: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (length, rest) = file.split_first_chunk::<2>()?;
    let (value, rest) = rest.split_at_checked(usize::from(u16::from_be_bytes(*length)))?;
    *file = rest;
    Some(value)
}

/// The X server to forward to.
#[derive(Debug)]
pub struct Local {
    pub display: Display,
    /// `None` when the server lets this user in without one.
    pub cookie: Option<Cookie>,
}

impl Local {
    /// The server named by `DISPLAY`, with its cookie from `XAUTHORITY` or
    /// `~/.Xauthority`. `None` without a usable local display.
    pub fn from_environment() -> Option<Self> {
        let display = Display::parse(&std::env::var("DISPLAY").ok()?)?;
        let file = std::env::var_os("XAUTHORITY")
            .map(PathBuf::from)
            .or_else(|| Some(Path::new(&std::env::var_os("HOME")?).join(".Xauthority")));
        let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
        let cookie = file
            .and_then(|path| read(&path))
            .and_then(|file| Cookie::from_authority(&file, display.number(), host.trim_end()));
        Some(Self { display, cookie })
    }
}

/// A regular file of a sensible size.
fn read(path: &Path) -> Option<Zeroizing<Vec<u8>>> {
    let about = std::fs::metadata(path).ok()?;
    (about.is_file() && about.len() <= MAX_AUTHORITY)
        .then(|| std::fs::read(path).ok().map(Zeroizing::new))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_local_displays_only() {
        let tcp = Display::parse("localhost:10.2").expect("display");
        assert_eq!(tcp.address, Address::Tcp(6010));
        assert_eq!((tcp.number(), tcp.screen()), (10, 2));
        #[cfg(unix)]
        for value in [":3", "unix:3"] {
            let display = Display::parse(value).expect("display");
            assert_eq!(display.address, Address::Socket("/tmp/.X11-unix/X3".into()));
        }
        for wrong in [
            "",
            "0",
            ":",
            ":x",
            ":+1",
            ":1.",
            ":-1",
            ":59536",
            "example.com:0",
            "192.0.2.1:0",
        ] {
            assert_eq!(Display::parse(wrong), None, "{wrong}");
        }
    }

    fn entry(family: u16, address: &str, number: &str, name: &str, data: &[u8]) -> Vec<u8> {
        let mut out = family.to_be_bytes().to_vec();
        for value in [address.as_bytes(), number.as_bytes(), name.as_bytes(), data] {
            out.extend_from_slice(&u16::try_from(value.len()).expect("short").to_be_bytes());
            out.extend_from_slice(value);
        }
        out
    }

    #[test]
    fn finds_the_cookie_of_this_display_and_computer() {
        let file = [
            entry(256, "other", "0", PROTOCOL, &[1; 16]),
            entry(256, "here", "1", PROTOCOL, &[2; 16]),
            entry(256, "here", "0", "XDM-AUTHORIZATION-1", &[3; 16]),
            entry(256, "here", "0", PROTOCOL, &[4; 8]),
            entry(256, "here", "0", PROTOCOL, &[5; 16]),
        ]
        .concat();
        let found = Cookie::from_authority(&file, 0, "here").expect("found");
        assert_eq!(*found.0, [5; 16]);
        let wild = entry(0xffff, "", "", PROTOCOL, &[6; 16]);
        let found = Cookie::from_authority(&wild, 7, "here").expect("found");
        assert_eq!(*found.0, [6; 16]);
        assert!(Cookie::from_authority(&file, 2, "here").is_none());
        // Cut off anywhere before the wanted entry is complete.
        for end in 0..file.len() {
            assert!(Cookie::from_authority(&file[..end], 0, "here").is_none());
        }
    }
}
