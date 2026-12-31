//! Reading the session lists of other programs. Parsing only: nothing is read
//! from disk or the network here, and passwords are never taken over.
//!
//! Every input may be hostile. Sizes are limited, unreadable entries are
//! skipped and reported, and nothing from a file is ever run.

pub mod hostkeys;
pub mod mobaxterm;
pub mod ppk;
pub mod putty;
mod text;

pub use text::invisible;
pub mod xshell;

/// Larger session files are refused.
pub const MAX_FILE: usize = 4 * 1024 * 1024;
/// A file with more entries than this is refused.
pub const MAX_SESSIONS: usize = 5000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    TooLarge,
    TooManySessions,
    /// The content is not of the expected kind.
    NotThisFormat,
}

/// Where a session connects to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Target {
    Ssh { host: String, port: Option<u16> },
    Telnet { host: String, port: Option<u16> },
    Serial { line: String, baud: Option<u32> },
}

/// A setting of the old session that was not taken over. Without it the
/// connection may behave differently, so the user has to be told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dropped {
    Proxy,
    JumpHost,
    Forwarding,
    /// A command to run after login. Never imported.
    Command,
    /// A key reference that is not usable.
    Key,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Session {
    pub name: String,
    /// Path with `/` between the parts, empty at the top.
    pub folder: String,
    pub target: Target,
    pub user: Option<String>,
    /// The key as the other program wrote it: a path, or for Xshell a name in
    /// its own key store. Untrusted: do not open it without the user asking,
    /// a path on a network share sends the Windows login to that server.
    pub key: Option<String>,
    pub dropped: Vec<Dropped>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reason {
    /// A kind of session this program does not open, such as RDP.
    Unsupported,
    /// No usable address, port or user name.
    Invalid,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Skipped {
    pub name: String,
    pub reason: Reason,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Import {
    pub sessions: Vec<Session>,
    pub skipped: Vec<Skipped>,
}

impl Import {
    fn add(&mut self, name: &str, entry: Result<Session, Reason>) -> Result<(), Error> {
        if self.sessions.len() + self.skipped.len() >= MAX_SESSIONS {
            return Err(Error::TooManySessions);
        }
        match entry {
            Ok(session) => self.sessions.push(session),
            Err(reason) => self.skipped.push(Skipped {
                name: text::name(name),
                reason,
            }),
        }
        Ok(())
    }
}
