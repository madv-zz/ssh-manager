//! Shared host lists: the format, where they come from, what changed against
//! what the user accepted, and publishing without overwriting anyone.
//!
//! Everything read from a source is hostile. A list holds no secrets: there is
//! no field for one, and unknown fields are refused.

mod file;
mod format;
#[cfg(feature = "git")]
mod git;
mod state;

pub use file::{Conflict, Edit, FileSource, LIST_NAME};
pub use format::{Access, Host, List, MAX_BYTES, MAX_HOSTS, is_label};
#[cfg(feature = "git")]
pub use git::{Cancel, GitSource, Remote, Ssh, remove_leftovers};
pub use state::{Change, Kind, State, Warning};

/// The process that made a temporary git repository, when `name` is one:
/// `git-PROCESS-COUNT-TIME`.
pub fn scratch_owner(name: &str) -> Option<u32> {
    let parts: Vec<&str> = name.strip_prefix("git-")?.split('-').collect();
    let digits = |part: &&str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if parts.len() != 3 || !parts.iter().all(digits) {
        return None;
    }
    parts[0].parse().ok()
}

/// Anything a list can be fetched from. A file, or with the
/// feature `git` a repository; NetBox (the `netbox` crate) feeds the same
/// [`State::review`]. Publishing is not part of this: not every source
/// can be written.
pub trait Source {
    fn fetch(&self) -> Result<List, Error>;
}

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    /// Larger than [`MAX_BYTES`] or more than [`MAX_HOSTS`].
    TooLarge,
    /// Not a list. The line, when it is known.
    Syntax(Option<usize>),
    /// Written by a newer version of this program.
    Newer,
    /// A value that is not allowed: which host (when known) and which field.
    Invalid {
        host: Option<String>,
        field: &'static str,
    },
    /// The list may only be published by its administrators.
    NotAllowed,
    /// Someone else is publishing right now; try again.
    InUse,
    /// The file changed while publishing. Nothing was written; try again.
    Changed,
    /// Others changed the same hosts. Nothing was written.
    Conflicts(Vec<Conflict>),
    /// The change no longer fits what is accepted; review again.
    Stale,
    /// There is already a list here.
    Exists,
    /// git is not installed.
    NoGit,
    /// Stopped on request; nothing was published.
    Cancelled,
    /// Stopped while publishing: the server may or may not have the change.
    Unconfirmed,
    /// git failed. What it said, without control characters.
    Git(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(error) => write!(f, "{error}"),
            Error::TooLarge => f.write_str("the list is too large"),
            Error::Syntax(Some(line)) => write!(f, "not a host list (line {line})"),
            Error::Syntax(None) => f.write_str("not a host list"),
            Error::Newer => f.write_str("the list was written by a newer version"),
            Error::Invalid {
                host: Some(id),
                field,
            } => write!(f, "host {id}: {field} is not allowed"),
            Error::Invalid { host: None, field } => write!(f, "{field} is not allowed"),
            Error::NotAllowed => f.write_str("only administrators may publish this list"),
            Error::InUse => f.write_str("someone else is publishing this list"),
            Error::Changed => f.write_str("the list changed while publishing"),
            Error::Conflicts(conflicts) => {
                write!(f, "{} hosts were changed by someone else", conflicts.len())
            }
            Error::Stale => f.write_str("the change is out of date"),
            Error::Exists => f.write_str("there is already a list here"),
            Error::NoGit => f.write_str("git is not installed"),
            Error::Cancelled => f.write_str("stopped"),
            Error::Unconfirmed => {
                f.write_str("stopped while publishing; the list may or may not have been published")
            }
            Error::Git(said) => write!(f, "git: {said}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Error::Io(error)
    }
}
