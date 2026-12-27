//! Sending one file.
//!
//! The data goes into a new `.part` file next to the destination on the
//! server. Only when all of it has arrived does it get the real name, so a
//! file with that name is never half of one.

use std::collections::VecDeque;
use std::fs::{File, Metadata};
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use russh_sftp::client::RawSftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};

use crate::remote::split;
use crate::{Cancel, Error, Existing, Kind, Progress, Sftp};

/// Bytes sent in one request; every server takes this much.
const CHUNK: usize = 32 * 1024;
/// Requests on their way at once, so that distance costs less speed.
const WINDOW: usize = 16;

impl Sftp {
    /// Send a file and return its size. `remote` is the full path on the
    /// server, see [`crate::remote_path`]. A symbolic link is not followed,
    /// here or there.
    ///
    /// On any error, and when cancelled or dropped, the destination is as it
    /// was and the partial data is removed. When the connection is gone the
    /// partial data stays behind, under a name ending in `.part`.
    pub async fn upload(
        &self,
        source: &Path,
        remote: &[u8],
        existing: Existing,
        cancel: &Cancel,
        progress: impl FnMut(Progress),
    ) -> Result<u64, Error> {
        let (part, size) = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(Error::Cancelled),
            result = self.stage(source, remote, existing, cancel, progress) => result?,
        };
        // Outside the select: once asked for, the outcome is waited for.
        self.publish(part, remote, existing).await?;
        Ok(size)
    }

    /// Put all of the file in a `.part` file on the server.
    async fn stage(
        &self,
        source: &Path,
        remote: &[u8],
        existing: Existing,
        cancel: &Cancel,
        mut progress: impl FnMut(Progress),
    ) -> Result<(RemotePart, u64), Error> {
        let (directory, _) = split(remote)?;
        let (mut file, metadata) = open_source(source)?;
        let total = metadata.len();
        let old = match self.raw.lstat(remote).await {
            Ok(found) => Some(found.attrs),
            Err(SftpError::Status(status)) if status.status_code == StatusCode::NoSuchFile => None,
            Err(error) => return Err(error.into()),
        };
        if let Some(old) = &old {
            if existing == Existing::Refuse {
                return Err(Error::Exists);
            }
            if Kind::of(old.permissions) != Kind::File {
                return Err(Error::NotAFile);
            }
        }
        // A replaced file keeps its permissions, a new one gets the local ones.
        let mode = old
            .as_ref()
            .and_then(|old| old.permissions)
            .unwrap_or_else(|| mode_of(&metadata))
            & 0o777;
        let attributes = FileAttributes {
            permissions: Some(mode),
            ..FileAttributes::empty()
        };

        let mut part = RemotePart::in_directory(&self.raw, directory);
        let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE;
        let opened = self
            .raw
            .open(part.path.clone(), flags, attributes.clone())
            .await
            .inspect_err(|error| {
                // Refused: whatever has that name is not ours to remove.
                if matches!(error, SftpError::Status(_)) {
                    part.keep();
                }
            })?;
        let handle = self.close_later(opened.handle);
        if old.is_some() {
            // The server's umask may have taken bits away at creation.
            self.raw.fsetstat(handle.handle.clone(), attributes).await?;
        }

        let mut window = VecDeque::with_capacity(WINDOW);
        let (mut sent, mut received) = (0u64, 0u64);
        let mut buffer = vec![0; CHUNK];
        let mut end = false;
        progress(Progress { received, total });
        loop {
            while !end && window.len() < WINDOW {
                let length = match file.read(&mut buffer) {
                    Ok(length) => length,
                    Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                    Err(error) => return Err(error.into()),
                };
                if length == 0 {
                    end = true;
                    break;
                }
                let offset = sent;
                sent += length as u64;
                if sent > total {
                    return Err(Error::Changed { expected: total });
                }
                let write = self
                    .raw
                    .write_nowait(&handle.handle, offset, &buffer[..length])?;
                window.push_back((write, length as u64));
            }
            let Some((write, length)) = window.pop_front() else {
                break;
            };
            write.await?;
            received += length;
            progress(Progress { received, total });
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
        }
        if sent != total {
            return Err(Error::Incomplete {
                expected: total,
                received: sent,
            });
        }
        match self.raw.fsync(handle.handle.clone()).await {
            Ok(_) => {}
            // Not every server has this extension.
            Err(SftpError::Status(status)) if status.status_code == StatusCode::OpUnsupported => {}
            Err(error) => return Err(error.into()),
        }
        let there = self.raw.fstat(handle.handle.clone()).await?.attrs.size;
        match there {
            Some(size) if size == total => {}
            Some(size) => {
                return Err(Error::Incomplete {
                    expected: total,
                    received: size,
                });
            }
            None => return Err(Error::NoSize),
        }
        handle.close().await?;
        Ok((part, total))
    }

    async fn publish(
        &self,
        mut part: RemotePart,
        remote: &[u8],
        existing: Existing,
    ) -> Result<(), Error> {
        let renamed = match existing {
            // The protocol requires this to fail when the name is taken.
            Existing::Refuse => self.raw.rename(part.path.clone(), remote).await,
            Existing::Replace => self.raw.posix_rename(part.path.clone(), remote).await,
        };
        match renamed {
            Ok(_) => {
                part.keep();
                Ok(())
            }
            Err(SftpError::Status(status))
                if existing == Existing::Replace
                    && status.status_code == StatusCode::OpUnsupported =>
            {
                Err(Error::CannotReplace)
            }
            Err(error) => {
                if existing == Existing::Refuse && self.raw.lstat(remote).await.is_ok() {
                    return Err(Error::Exists);
                }
                Err(error.into())
            }
        }
    }
}

/// Open the file the user picked: an ordinary file, not a link to one.
fn open_source(source: &Path) -> Result<(File, Metadata), Error> {
    let picked = source.symlink_metadata()?;
    // Looked at before opening: opening a pipe would wait for a writer.
    if !picked.is_file() {
        return Err(Error::NotAFile);
    }
    let file = File::open(source)?;
    let opened = file.metadata()?;
    if !opened.is_file() || !same_file(&picked, &opened) {
        return Err(Error::NotAFile);
    }
    Ok((file, opened))
}

/// Whether nothing else was put in its place between looking and opening.
#[cfg(unix)]
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

#[cfg(not(unix))]
fn same_file(_: &Metadata, _: &Metadata) -> bool {
    true
}

#[cfg(unix)]
fn mode_of(metadata: &Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode()
}

#[cfg(not(unix))]
fn mode_of(_: &Metadata) -> u32 {
    0o600
}

/// The file being written on the server, removed again unless it got its real
/// name. Removal does not make the caller wait for a server that may no longer
/// answer.
struct RemotePart {
    raw: Arc<RawSftpSession>,
    path: Vec<u8>,
    remove: bool,
}

impl RemotePart {
    fn in_directory(raw: &Arc<RawSftpSession>, directory: &[u8]) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        // Not built from the destination's name, which may be as long as a
        // name can be.
        let name = format!(
            ".upload-{time}-{}.part",
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        Self {
            raw: raw.clone(),
            path: [directory, name.as_bytes()].concat(),
            remove: true,
        }
    }

    fn keep(&mut self) {
        self.remove = false;
    }
}

impl Drop for RemotePart {
    fn drop(&mut self) {
        if !self.remove {
            return;
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let (raw, path) = (self.raw.clone(), std::mem::take(&mut self.path));
            runtime.spawn(async move {
                let _ = raw.remove(path).await;
            });
        }
    }
}
