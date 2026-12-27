//! What is in a directory.

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{File, StatusCode};

use crate::{Error, Sftp, printable};

/// More names than this are not collected.
const MAX_ENTRIES: usize = 100_000;
/// Nor more bytes of names than this.
const MAX_NAME_BYTES: usize = 8 << 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Directory,
    File,
    /// What it points to is not looked up.
    Link,
    /// A device, pipe, socket or something the server did not say.
    Other,
}

impl Kind {
    pub(crate) fn of(permissions: Option<u32>) -> Self {
        match permissions.map(|mode| mode & 0o170_000) {
            Some(0o040_000) => Self::Directory,
            Some(0o100_000) => Self::File,
            Some(0o120_000) => Self::Link,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    /// The name as the server has it; not necessarily UTF-8. It never holds a
    /// slash or a zero byte and is never `.` or `..`.
    pub name: Vec<u8>,
    pub kind: Kind,
    pub size: Option<u64>,
    /// Seconds since 1970.
    pub modified: Option<u32>,
    pub permissions: Option<u32>,
}

impl Entry {
    /// The name, made safe to show.
    pub fn label(&self) -> String {
        printable(&String::from_utf8_lossy(&self.name))
    }

    /// The full path, for an entry listed from `directory`.
    pub fn path_in(&self, directory: &[u8]) -> Vec<u8> {
        let mut path = directory.to_vec();
        if !path.is_empty() && !path.ends_with(b"/") {
            path.push(b'/');
        }
        path.extend_from_slice(&self.name);
        path
    }
}

#[derive(Debug, Default)]
pub struct Listing {
    /// Directories first, then by name.
    pub entries: Vec<Entry>,
    /// How many names were left out because no file can be called that.
    pub refused: usize,
    /// The directory holds more than is shown.
    pub truncated: bool,
}

impl Listing {
    /// Take in one answer. `false` when no more should be asked for.
    fn add(&mut self, files: Vec<File>, seen: &mut usize, bytes: &mut usize) -> bool {
        for file in files {
            let name = file.filename.into_bytes();
            *seen += 1;
            *bytes += name.len();
            if *seen > MAX_ENTRIES || *bytes > MAX_NAME_BYTES {
                self.truncated = true;
                return false;
            }
            if matches!(name.as_slice(), b"." | b"..") {
                continue;
            }
            if name.is_empty() || name.contains(&b'/') || name.contains(&0) {
                self.refused += 1;
                continue;
            }
            self.entries.push(Entry {
                name,
                kind: Kind::of(file.attrs.permissions),
                size: file.attrs.size,
                modified: file.attrs.mtime,
                permissions: file.attrs.permissions,
            });
        }
        true
    }
}

impl Sftp {
    /// The content of a directory. Dropping the future stops it.
    pub async fn list(&self, directory: &[u8]) -> Result<Listing, Error> {
        let handle = self.close_later(self.raw.opendir(directory).await?.handle);
        let mut listing = Listing::default();
        let (mut seen, mut bytes) = (0, 0);
        loop {
            let files = match self.raw.readdir(handle.handle.clone()).await {
                Ok(names) => names.files,
                Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => break,
                Err(error) => return Err(error.into()),
            };
            // An answer without names would let a server keep us asking.
            if files.is_empty() {
                return Err(Error::Protocol);
            }
            if !listing.add(files, &mut seen, &mut bytes) {
                break;
            }
        }
        listing.entries.sort_by(|a, b| {
            (a.kind != Kind::Directory, &a.name).cmp(&(b.kind != Kind::Directory, &b.name))
        });
        Ok(listing)
    }
}
