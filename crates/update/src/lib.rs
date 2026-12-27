//! Updating the program from a signed release. This part: the signed list of
//! files and its signature.

mod manifest;
mod sign;
mod source;
mod version;

pub use manifest::{File, MAX_FILE, MAX_MANIFEST, Manifest, Platform};
pub use sign::{PublicKey, SigningKey};
pub use source::{MANIFEST, SIGNATURE};
pub use version::Version;

/// Never holds anything a server sent, nor a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// This build has no release key, or there is no release for this platform.
    Unsupported,
    /// The signature is not the maintainer's.
    Signature,
    /// The signing key cannot be read.
    Key,
    /// Signed, but not a manifest this version understands.
    Malformed,
    TooLarge,
    /// The offered version is the one running or older.
    NotNewer(Version),
    /// Older than a version that was offered before.
    Rollback(Version),
    /// A file is not the one that was signed.
    Mismatch,
    Tls(String),
    Unreachable(std::io::ErrorKind),
    Timeout,
    Redirect,
    Status(u16),
    Protocol,
    File(std::io::ErrorKind),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unsupported => f.write_str("this build cannot check updates"),
            Error::Signature => f.write_str("the signature is wrong; the update is refused"),
            Error::Key => f.write_str("the signing key cannot be read"),
            Error::Malformed => f.write_str("this is not an update list this version understands"),
            Error::TooLarge => f.write_str("the update is too large"),
            Error::NotNewer(v) => write!(f, "version {v} is not newer than the running one"),
            Error::Rollback(v) => write!(
                f,
                "version {v} is older than one offered before; the update is refused"
            ),
            Error::Mismatch => f.write_str("a downloaded file is not the signed one"),
            Error::Tls(why) => write!(f, "secure connection refused: {why}"),
            Error::Unreachable(kind) => write!(f, "the update site cannot be reached: {kind}"),
            Error::Timeout => f.write_str("the update site did not answer in time"),
            Error::Redirect => f.write_str("the update site redirects somewhere unexpected"),
            Error::Status(code) => write!(f, "the update site answered with HTTP status {code}"),
            Error::Protocol => f.write_str("the update site does not answer as expected"),
            Error::File(kind) => write!(f, "file error: {kind}"),
        }
    }
}

impl std::error::Error for Error {}
