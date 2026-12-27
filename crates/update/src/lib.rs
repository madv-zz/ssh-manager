//! Updating the program from a signed release, over HTTPS or from a folder.
//!
//! Nothing happens on its own: making a [`Https`] or a [`Folder`] opens no
//! connection and reads no file; only [`check`] and [`Offer::download`] do.
//!
//! The order is fixed by the types. [`check`] verifies the signature of the
//! manifest before reading a byte of it, and only then returns an [`Offer`]
//! for a newer version for this platform. [`Offer::download`] returns an
//! [`Update`] only when every file has the signed size and hash, and only an
//! [`Update`] can be installed.

mod http;
mod install;
mod manifest;
mod sign;
mod source;
mod version;

use aws_lc_rs::digest::{SHA256, digest};

pub use install::Installed;
pub use manifest::{File, MAX_FILE, MAX_MANIFEST, Manifest, Platform};
pub use sign::{PublicKey, SigningKey};
pub use source::{Folder, Https, MANIFEST, SIGNATURE, Source};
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

/// What is running now.
#[derive(Clone, Copy, Debug)]
pub struct Running {
    pub version: Version,
    pub platform: Platform,
    /// The highest version any earlier [`Offer`] had. The caller keeps this,
    /// so that someone who controls the download cannot later offer an older
    /// release that is still newer than the running one.
    pub highest_seen: Option<Version>,
}

/// A newer release whose manifest carries a good signature.
#[derive(Debug)]
pub struct Offer {
    pub version: Version,
    /// Seconds since 1970.
    pub released: u64,
    platform: Platform,
    files: Vec<File>,
}

/// Read the signed list of a release and decide whether it is an update.
pub fn check(source: &dyn Source, key: PublicKey, running: Running) -> Result<Offer, Error> {
    let manifest = source.get(None, MANIFEST, MAX_MANIFEST)?;
    let signature = source.get(None, SIGNATURE, 64)?;
    // Nothing of the manifest is looked at before this.
    key.verify(&manifest, &signature)?;
    let manifest = Manifest::parse(&manifest)?;
    if manifest.version <= running.version {
        return Err(Error::NotNewer(manifest.version));
    }
    if running.highest_seen.is_some_and(|h| manifest.version < h) {
        return Err(Error::Rollback(manifest.version));
    }
    let files: Vec<File> = manifest
        .files
        .into_iter()
        .filter(|f| f.platform == running.platform)
        .collect();
    if files.is_empty() {
        return Err(Error::Unsupported);
    }
    Ok(Offer {
        version: manifest.version,
        released: manifest.released,
        platform: running.platform,
        files,
    })
}

/// Verified files, held in memory until installed.
#[derive(Debug)]
pub struct Update {
    pub version: Version,
    platform: Platform,
    files: Vec<(String, Vec<u8>)>,
}

pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut hash = [0; 32];
    hash.copy_from_slice(digest(&SHA256, bytes).as_ref());
    hash
}

impl Offer {
    /// Fetch every file and compare it with the signed size and hash.
    pub fn download(self, source: &dyn Source) -> Result<Update, Error> {
        let mut files = Vec::with_capacity(self.files.len());
        for file in &self.files {
            let size = usize::try_from(file.size).map_err(|_| Error::TooLarge)?;
            let bytes = source.get(Some(self.version), &file.asset, size)?;
            if bytes.len() != size || sha256(&bytes) != file.sha256 {
                return Err(Error::Mismatch);
            }
            files.push((file.name.clone(), bytes));
        }
        Ok(Update {
            version: self.version,
            platform: self.platform,
            files,
        })
    }
}
