//! Fetching one file.
//!
//! The data goes into a new `.part` file next to the destination. Only when
//! all of it has arrived and is on disk does it get the real name, so a file
//! with that name is never half of one.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{Data, FileAttributes, OpenFlags, SftpHandle, StatusCode};
use tokio::task::JoinHandle;

use crate::{Cancel, Error, Kind, Sftp};

/// Bytes asked for in one request.
const CHUNK: u32 = 32 * 1024;
/// Requests on their way at once, so that distance costs less speed.
const WINDOW: usize = 16;

/// What to do when the destination already exists.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Existing {
    #[default]
    Refuse,
    /// Only after the user has agreed to it.
    Replace,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Progress {
    /// Bytes that have arrived: here for a download, at the server for an
    /// upload.
    pub received: u64,
    pub total: u64,
}

impl Sftp {
    /// Fetch a file and return its size. See [`crate::destination_in`] for a
    /// safe destination. A symbolic link is followed.
    ///
    /// On any error, and when cancelled or dropped, nothing is left at the
    /// destination and the partial data is removed.
    pub async fn download(
        &self,
        remote: &[u8],
        destination: &Path,
        existing: Existing,
        cancel: &Cancel,
        progress: impl FnMut(Progress),
    ) -> Result<u64, Error> {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(Error::Cancelled),
            result = self.fetch(remote, destination, existing, cancel, progress) => result,
        }
    }

    async fn fetch(
        &self,
        remote: &[u8],
        destination: &Path,
        existing: Existing,
        cancel: &Cancel,
        mut progress: impl FnMut(Progress),
    ) -> Result<u64, Error> {
        // Better to say so now than after the transfer.
        if existing == Existing::Refuse && destination.symlink_metadata().is_ok() {
            return Err(Error::Exists);
        }
        // Looked at before opening: opening a pipe can hang the server.
        size_of(&self.raw.stat(remote).await?.attrs)?;
        let opened = self
            .raw
            .open(remote, OpenFlags::READ, FileAttributes::empty())
            .await?;
        let handle = self.close_later(opened.handle);
        let total = size_of(&self.raw.fstat(handle.handle.clone()).await?.attrs)?;

        let (part, mut file) = Part::beside(destination)?;
        let mut window = VecDeque::with_capacity(WINDOW);
        let (mut next, mut received, mut chunk) = (0u64, 0u64, CHUNK);
        progress(Progress { received, total });
        loop {
            // Requests reach one past the size, to hear from the server that
            // the file ends there.
            while window.len() < WINDOW && (next <= total || window.is_empty()) {
                window.push_back(self.read(handle.handle.clone(), next, chunk));
                next = next.saturating_add(u64::from(chunk));
            }
            let Some(mut request) = window.pop_front() else {
                return Err(Error::Protocol);
            };
            let data = match (&mut request.0).await.map_err(|_| Error::Lost)? {
                Ok(data) => data.data,
                Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => break,
                Err(error) => return Err(error.into()),
            };
            let length = u32::try_from(data.len()).map_err(|_| Error::Protocol)?;
            if length == 0 || length > chunk {
                return Err(Error::Protocol);
            }
            received += u64::from(length);
            if received > total {
                return Err(Error::Changed { expected: total });
            }
            file.write_all(&data)?;
            progress(Progress { received, total });
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            // A short answer: what was asked beyond it starts too far.
            if length < chunk {
                window.clear();
                next = received;
                chunk = length.max(4096);
            }
        }
        if received != total {
            return Err(Error::Incomplete {
                expected: total,
                received,
            });
        }
        file.sync_all()?;
        drop(file);
        part.publish(destination, existing)?;
        Ok(total)
    }

    fn read(&self, handle: SftpHandle, offset: u64, length: u32) -> Request {
        let raw = self.raw.clone();
        Request(tokio::spawn(async move {
            raw.read(handle, offset, length).await
        }))
    }
}

/// A read that is on its way; forgotten requests are stopped.
struct Request(JoinHandle<Result<Data, SftpError>>);

impl Drop for Request {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The size of a regular file, or why it cannot be fetched.
fn size_of(attributes: &FileAttributes) -> Result<u64, Error> {
    // A server that leaves out the type is taken at its word that it can be read.
    let typed = attributes
        .permissions
        .is_some_and(|mode| mode & 0o170_000 != 0);
    if typed && Kind::of(attributes.permissions) != Kind::File {
        return Err(Error::NotAFile);
    }
    attributes.size.ok_or(Error::NoSize)
}

/// The file being written, removed again unless it got its real name.
struct Part(PathBuf);

impl Part {
    fn beside(destination: &Path) -> Result<(Self, File), Error> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let directory = destination
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        // Not built from the destination's name, which may be as long as a
        // name can be.
        let path = directory.join(format!(
            ".download-{}-{}-{time}.part",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let file = File::options().write(true).create_new(true).open(&path)?;
        Ok((Self(path), file))
    }

    fn publish(&self, destination: &Path, existing: Existing) -> Result<(), Error> {
        if existing == Existing::Replace {
            return Ok(fs::rename(&self.0, destination)?);
        }
        // A second name for the same file: atomic, and fails if it is taken.
        match fs::hard_link(&self.0, destination) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Err(Error::Exists),
            // FAT and exFAT, as on most USB sticks, have no second names.
            Err(_) => self.claim_and_move(destination),
        }
    }

    /// Take the name with an empty file that did not exist, then move the data
    /// over it. Only a crash between the two leaves the empty file behind.
    fn claim_and_move(&self, destination: &Path) -> Result<(), Error> {
        File::options()
            .write(true)
            .create_new(true)
            .open(destination)
            .map_err(|error| match error.kind() {
                ErrorKind::AlreadyExists => Error::Exists,
                _ => Error::Local(error),
            })?;
        fs::rename(&self.0, destination).map_err(|error| {
            let _ = fs::remove_file(destination);
            Error::Local(error)
        })
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        // Gone already when it was renamed.
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;

    use super::{Existing, Part};
    use crate::Error;

    /// The way for file systems without hard links, and the check at the end
    /// against a file that appeared during the transfer.
    #[test]
    fn publishing_never_replaces_a_file_unasked() {
        let dir = std::env::temp_dir().join(format!("part-test-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("dir");
        type Way = fn(&Part, &std::path::Path) -> Result<(), Error>;
        let ways: [Way; 2] = [
            |part, to| part.publish(to, Existing::Refuse),
            Part::claim_and_move,
        ];
        for (number, way) in ways.into_iter().enumerate() {
            let to = dir.join(number.to_string());
            let (part, mut file) = Part::beside(&to).expect("part");
            file.write_all(b"new").expect("write");
            fs::write(&to, b"old").expect("appears meanwhile");
            assert!(matches!(way(&part, &to), Err(Error::Exists)));
            assert_eq!(fs::read(&to).expect("read"), b"old");
            fs::remove_file(&to).expect("remove");
            way(&part, &to).expect("publish");
            assert_eq!(fs::read(&to).expect("read"), b"new");
        }
        assert_eq!(fs::read_dir(&dir).expect("dir").count(), 2, "no parts left");
        fs::remove_dir_all(&dir).expect("clean up");
    }
}
