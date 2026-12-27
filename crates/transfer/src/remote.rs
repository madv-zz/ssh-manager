//! Renaming and removing on the server.
//!
//! Nothing is overwritten, a directory is only removed when it is empty, and
//! a symbolic link is renamed or removed itself, never what it points to.

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::StatusCode;

use crate::{Error, Kind, Sftp, printable};

/// The path of `name` inside `directory` on the server. The name must be a
/// single file name: it can never point outside the directory.
pub fn remote_path(directory: &[u8], name: &[u8]) -> Result<Vec<u8>, Error> {
    if !is_name(name) {
        return Err(Error::UnsafeName);
    }
    let mut path = directory.to_vec();
    if !path.is_empty() && !path.ends_with(b"/") {
        path.push(b'/');
    }
    path.extend_from_slice(name);
    Ok(path)
}

fn is_name(name: &[u8]) -> bool {
    !matches!(name, b"" | b"." | b"..") && !name.contains(&b'/') && !name.contains(&0)
}

/// Split a path into its directory, ending in a slash unless empty, and name.
///
/// A path ending in a slash is refused: servers follow a link written that way.
pub(crate) fn split(path: &[u8]) -> Result<(&[u8], &[u8]), Error> {
    let at = path.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1);
    let (directory, name) = path.split_at(at);
    if !is_name(name) || directory.contains(&0) {
        return Err(Error::UnsafeName);
    }
    Ok((directory, name))
}

/// Something that can be removed, as it was found. Show it to the user and
/// hand it to [`Sftp::remove`] once they have agreed.
#[derive(Debug)]
#[must_use = "nothing is removed until it is handed to `remove`"]
pub struct Removal {
    path: Vec<u8>,
    kind: Kind,
}

impl Removal {
    pub fn path(&self) -> &[u8] {
        &self.path
    }

    /// The whole path, made safe to show.
    pub fn label(&self) -> String {
        printable(&String::from_utf8_lossy(&self.path))
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }
}

impl Sftp {
    /// Look up what removing `path` would remove. Nothing changes yet.
    pub async fn removal(&self, path: &[u8]) -> Result<Removal, Error> {
        split(path)?;
        let found = self.raw.lstat(path).await?.attrs;
        Ok(Removal {
            path: path.to_vec(),
            kind: Kind::of(found.permissions),
        })
    }

    /// Remove one file, link or empty directory.
    pub async fn remove(&self, removal: Removal) -> Result<(), Error> {
        let Removal { path, kind } = removal;
        if Kind::of(self.raw.lstat(path.clone()).await?.attrs.permissions) != kind {
            return Err(Error::Replaced);
        }
        if kind != Kind::Directory {
            self.raw.remove(path).await?;
            return Ok(());
        }
        match self.raw.rmdir(path.clone()).await {
            Ok(_) => Ok(()),
            // The server's error does not say why, so look.
            Err(error) => match self.list(&path).await {
                Ok(listing) if !listing.entries.is_empty() || listing.refused > 0 => {
                    Err(Error::NotEmpty)
                }
                _ => Err(error.into()),
            },
        }
    }

    /// Give `path` another name in the same directory and return the new path.
    /// Never replaces anything.
    pub async fn rename(&self, path: &[u8], new_name: &[u8]) -> Result<Vec<u8>, Error> {
        let (directory, _) = split(path)?;
        let target = remote_path(directory, new_name)?;
        // The protocol already refuses a taken name, but not every server does.
        match self.raw.lstat(target.clone()).await {
            Ok(_) => return Err(Error::Exists),
            Err(SftpError::Status(status)) if status.status_code == StatusCode::NoSuchFile => {}
            Err(error) => return Err(error.into()),
        }
        self.raw.rename(path, target.clone()).await?;
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::{remote_path, split};

    #[test]
    fn a_new_name_stays_in_its_directory() {
        for bad in ["", ".", "..", "a/b", "../x", "/x", "a\0"] {
            assert!(remote_path(b"/d", bad.as_bytes()).is_err(), "{bad:?}");
        }
        assert_eq!(remote_path(b"/d", b"x").expect("name"), b"/d/x");
        assert_eq!(remote_path(b"/", b"x").expect("name"), b"/x");
        assert_eq!(remote_path(b"", b"x").expect("name"), b"x");
    }

    #[test]
    fn paths_that_mean_more_than_one_thing_are_refused() {
        for bad in ["", "/", "a/", "link/", "/d/.", "/d/..", "..", "a\0/b"] {
            assert!(split(bad.as_bytes()).is_err(), "{bad:?}");
        }
        let (directory, name) = split(b"/d/e/f").expect("path");
        assert_eq!((directory, name), (&b"/d/e/"[..], &b"f"[..]));
        assert_eq!(split(b"f").expect("path").0, b"");
    }
}
