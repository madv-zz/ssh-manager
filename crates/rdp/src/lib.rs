//! A Remote Desktop (RDP) client without a user interface, on top of IronRDP.
//!
//! Nothing is opened until [`connect`] is called. The login is always Network
//! Level Authentication (CredSSP inside TLS): a server that offers anything
//! else is refused. NTLM is refused unless the caller allows it.
//!
//! The server certificate is pinned on first use, and the caller decides: an
//! unknown certificate gives [`Error::UnknownCertificate`] with its
//! fingerprint before any credential is sent, and a certificate other than the
//! pinned one gives [`Error::CertificateChanged`].
//!
//! The server is not trusted: the screen size, the clipboard and the time to
//! connect are bounded, redirects are not followed, and no error repeats
//! anything the server sent. IronRDP decodes what the server sends; a panic in
//! it ends the program (`panic = "abort"`).
//!
//! The password is handed to IronRDP, which keeps a copy that is not wiped
//! until the connection is set up. IronRDP logs through `tracing`/`log`; the
//! program must not enable debug logging for it.

mod clipboard;
mod input;
mod kdc;
mod session;
mod tls;

use std::fmt;
use std::str::FromStr;

use zeroize::Zeroizing;

pub use input::{Input, Key, MouseButton};
pub use session::{Event, Frame, Session, connect};

/// The smallest and largest width or height of a remote screen, in pixels.
pub const MIN_SIDE: u16 = 200;
pub const MAX_SIDE: u16 = 8192;
/// The most bytes of clipboard text accepted from either side.
pub const MAX_CLIPBOARD: usize = 1024 * 1024;

/// SHA-256 of the server certificate.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    pub fn of(certificate_der: &[u8]) -> Self {
        let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, certificate_der);
        let mut bytes = [0; 32];
        bytes.copy_from_slice(digest.as_ref());
        Self(bytes)
    }
}

/// `SHA256:` and 64 hexadecimal digits; [`FromStr`] reads it back.
impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SHA256:")?;
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for Fingerprint {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        let hex = text.strip_prefix("SHA256:").ok_or(Error::Fingerprint)?;
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::Fingerprint);
        }
        let mut bytes = [0; 32];
        for (at, byte) in bytes.iter_mut().enumerate() {
            *byte =
                u8::from_str_radix(&hex[2 * at..2 * at + 2], 16).map_err(|_| Error::Fingerprint)?;
        }
        Ok(Self(bytes))
    }
}

/// Whether NTLM may be used to log in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ntlm {
    /// Kerberos only. This needs the server's host name (not an IP address),
    /// a domain account and a reachable domain controller.
    #[default]
    Forbid,
    /// NTLM where Kerberos is not possible: local accounts, IP addresses.
    Allow,
}

/// What to connect to and as whom.
pub struct Options {
    pub host: String,
    pub port: u16,
    /// `user`, `user@domain` or `DOMAIN\user`.
    pub username: String,
    pub domain: Option<String>,
    pub password: Zeroizing<String>,
    /// The certificate accepted earlier for this server, if any.
    pub pin: Option<Fingerprint>,
    pub ntlm: Ntlm,
    /// The domain controller for Kerberos as `host` or `host:port`, reached
    /// over TCP. `None` lets the system look for one.
    pub kdc: Option<String>,
    pub width: u16,
    pub height: u16,
    /// Windows keyboard layout id, for example `0x0409`; 0 leaves it to the
    /// server.
    pub keyboard_layout: u32,
    /// Offer a text clipboard to the server.
    pub clipboard: bool,
}

impl Options {
    /// Port 3389, 1280 by 800, NTLM forbidden, no clipboard.
    pub fn new(host: &str, username: &str, password: Zeroizing<String>) -> Self {
        Self {
            host: host.to_owned(),
            port: 3389,
            username: username.to_owned(),
            domain: None,
            password,
            pin: None,
            ntlm: Ntlm::Forbid,
            kdc: None,
            width: 1280,
            height: 800,
            keyboard_layout: 0,
            clipboard: false,
        }
    }
}

impl fmt::Debug for Options {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Options")
            .field("host", &self.host)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

/// Never holds anything the server sent, nor the password.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The host, user name, password or domain controller cannot be used.
    Address,
    /// Not a `SHA256:` fingerprint.
    Fingerprint,
    Unreachable(std::io::ErrorKind),
    Timeout,
    /// The TLS connection failed.
    Tls,
    /// First connection: show this to the user, and set it as
    /// [`Options::pin`] if accepted.
    UnknownCertificate(Fingerprint),
    /// The server presents another certificate than the pinned one.
    CertificateChanged(Fingerprint),
    /// The server does not offer Network Level Authentication.
    NlaRequired,
    /// Wrong user name or password, or the account may not log in.
    Login,
    /// Kerberos could not be used and NTLM is not allowed.
    NtlmForbidden,
    /// The server did something the protocol does not allow, or that is not
    /// supported (such as redirecting to another server).
    Protocol,
    /// The server asked for a screen outside the limits.
    ScreenSize,
    /// The connection is gone.
    Closed,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Address => f.write_str("the address or account cannot be used"),
            Error::Fingerprint => f.write_str("this is not a certificate fingerprint"),
            Error::Unreachable(kind) => write!(f, "the server cannot be reached: {kind}"),
            Error::Timeout => f.write_str("the server did not answer in time"),
            Error::Tls => f.write_str("secure connection refused"),
            Error::UnknownCertificate(seen) => write!(f, "unknown certificate {seen}"),
            Error::CertificateChanged(seen) => {
                write!(f, "the certificate of the server has changed, now {seen}")
            }
            Error::NlaRequired => {
                f.write_str("the server does not offer Network Level Authentication")
            }
            Error::Login => f.write_str("the server refused the login"),
            Error::NtlmForbidden => f.write_str(
                "Kerberos cannot be used for this server and account, and NTLM is not allowed",
            ),
            Error::Protocol => {
                f.write_str("the server does not behave like a supported RDP server")
            }
            Error::ScreenSize => f.write_str("the server asked for an impossible screen size"),
            Error::Closed => f.write_str("the connection is closed"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => Error::Timeout,
            std::io::ErrorKind::UnexpectedEof
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::BrokenPipe => Error::Closed,
            kind => Error::Unreachable(kind),
        }
    }
}
