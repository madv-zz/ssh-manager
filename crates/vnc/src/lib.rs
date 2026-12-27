//! A VNC (RFB, RFC 6143) client: the remote screen as RGBA pixels, keyboard,
//! mouse and clipboard, over any asynchronous stream.
//!
//! [`connect`] reaches a server through an SSH connection or, when the caller
//! asks for that, directly; [`open`] speaks the protocol over a stream of the
//! caller. Both give a [`Reader`] and a [`Writer`]. The reader applies what the
//! server sends to its [`Framebuffer`]; after every [`Event::Updated`] the
//! caller asks for the next one with [`Writer::request_update`].
//!
//! VNC itself protects nothing: what is on the screen and what is typed is
//! readable on the way unless it goes through a tunnel.
//!
//! The server is not trusted: sizes, allocations and waiting times are bounded
//! and nothing it sends can cause a panic.

mod client;
mod framebuffer;
pub mod keys;
#[cfg(feature = "tunnel")]
mod route;

use std::time::Duration;

use zeroize::Zeroizing;

pub use client::{Event, Reader, Writer, open};
pub use framebuffer::{Framebuffer, Rect};
#[cfg(feature = "tunnel")]
pub use route::{Address, BoxedStream, Route, Stream, connect};

/// The most pixels of a remote screen, unless [`Options::max_pixels`] is lower:
/// 64 MiB of memory, enough for two 4K screens side by side.
pub const MAX_PIXELS: usize = 16_777_216;
/// The longest clipboard text taken from or sent to a server, in bytes.
pub const MAX_CLIPBOARD: usize = 1 << 20;

/// How to log in to the VNC server.
#[derive(Default)]
pub enum Auth {
    /// Only servers that ask for nothing. Meant for a server that listens on
    /// its own loopback interface and is reached through SSH.
    #[default]
    None,
    /// Also answer a password question. This is an exception that the caller
    /// has to choose: the scheme uses DES and only the first 8 bytes of the
    /// password (`docs/compliance.md`). A server that asks for nothing is still
    /// preferred, and then the password is not used.
    DesPassword(Zeroizing<String>),
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Auth::None => f.write_str("None"),
            Auth::DesPassword(_) => f.write_str("DesPassword(..)"),
        }
    }
}

#[derive(Debug)]
pub struct Options {
    pub auth: Auth,
    /// Leave other viewers of the same screen connected.
    pub shared: bool,
    /// How long logging in may take, and how long the server may stall in the
    /// middle of a message or while being written to. A screen on which
    /// nothing changes is silent for as long as it likes.
    pub timeout: Duration,
    /// The largest screen accepted, at most [`MAX_PIXELS`].
    pub max_pixels: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            auth: Auth::None,
            shared: true,
            timeout: Duration::from_secs(20),
            max_pixels: MAX_PIXELS,
        }
    }
}

/// Never holds a password. Text from the server is cut short and cleared of
/// control characters.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The connection broke or was closed.
    Io(std::io::ErrorKind),
    Timeout,
    /// The SSH server could not reach the VNC server.
    Tunnel(String),
    /// Not what an RFB server sends.
    Protocol(&'static str),
    /// The server wants a password, and using one was not chosen.
    PasswordNotAllowed,
    /// The server offers only ways to log in that are not supported.
    UnsupportedSecurity,
    /// The server refused, with its own words.
    Refused(String),
    /// The screen or a text is larger than accepted.
    TooLarge,
    /// The text has characters the VNC clipboard cannot carry (only Latin-1).
    ClipboardText,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(kind) => write!(f, "connection lost: {kind}"),
            Error::Timeout => f.write_str("the VNC server did not answer in time"),
            Error::Tunnel(why) => write!(f, "no tunnel to the VNC server: {why}"),
            Error::Protocol(what) => write!(f, "not a valid VNC server: {what}"),
            Error::PasswordNotAllowed => f.write_str(
                "the server asks for a VNC password, which is only used as a chosen exception",
            ),
            Error::UnsupportedSecurity => {
                f.write_str("the server offers no supported way to log in")
            }
            Error::Refused(why) => write!(f, "the VNC server refused: {why}"),
            Error::TooLarge => f.write_str("larger than is accepted"),
            Error::ClipboardText => f.write_str("the VNC clipboard cannot carry these characters"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Error::Io(error.kind())
    }
}
