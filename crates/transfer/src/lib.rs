//! Looking at, fetching, sending, renaming and removing files over SFTP.
//!
//! Everything the server sends is treated as hostile: names, sizes, the length
//! of a directory and the text of its error messages.

mod download;
mod list;
mod name;
mod remote;
mod upload;

use std::sync::Arc;

use russh_sftp::client::RawSftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{SftpHandle, StatusCode};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::watch;

pub use download::{Existing, Progress};
pub use list::{Entry, Kind, Listing};
pub use name::{destination_in, printable};
pub use remote::{Removal, remote_path};

/// The version of the protocol spoken here, which is what OpenSSH speaks.
const VERSION: u32 = 3;
/// How long a single request may go unanswered.
const REQUEST_SECONDS: u64 = 30;
/// Longest error text of a server that is passed on.
const MAX_MESSAGE: usize = 200;

#[derive(Debug)]
pub enum Error {
    /// The connection or the server refused the SFTP subsystem.
    Open(ssh::Error),
    NotFound,
    Denied,
    /// Another error of the server, with its text made safe to show.
    Server(String),
    /// The connection ended or the server's answer could not be read.
    Lost,
    Timeout,
    /// The server broke the rules of the protocol.
    Protocol,
    /// Only regular files are fetched, sent or replaced.
    NotAFile,
    /// The server does not say how large the file is, so it cannot be checked.
    NoSize,
    /// The name cannot safely be used for a local file.
    UnsafeName,
    /// The destination exists and replacing it was not asked for.
    Exists,
    Cancelled,
    /// The file ended before the size the server had given.
    Incomplete {
        expected: u64,
        received: u64,
    },
    /// The file turned out longer than the size it had at the start.
    Changed {
        expected: u64,
    },
    /// The server cannot replace a file in one step, and removing the old one
    /// first could lose it.
    CannotReplace,
    /// A directory is only removed when it is empty.
    NotEmpty,
    /// What is there now is another kind of thing than what was agreed to.
    Replaced,
    /// Reading or writing on this computer failed.
    Local(std::io::Error),
}

impl From<SftpError> for Error {
    fn from(error: SftpError) -> Self {
        match error {
            SftpError::Status(status) => match status.status_code {
                StatusCode::NoSuchFile => Self::NotFound,
                StatusCode::PermissionDenied => Self::Denied,
                StatusCode::NoConnection | StatusCode::ConnectionLost => Self::Lost,
                _ => Self::Server(printable(
                    &status
                        .error_message
                        .chars()
                        .take(MAX_MESSAGE)
                        .collect::<String>(),
                )),
            },
            SftpError::Timeout => Self::Timeout,
            // The library reports a stopped session in these two ways.
            SftpError::IO(_) | SftpError::UnexpectedBehavior(_) => Self::Lost,
            SftpError::UnexpectedPacket | SftpError::Limited(_) => Self::Protocol,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Local(error)
    }
}

/// Stops a transfer from outside. Clones share the same switch.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<watch::Sender<bool>>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    async fn cancelled(&self) {
        // Cannot fail: `self` holds the sending side.
        let _ = self.0.subscribe().wait_for(|cancelled| *cancelled).await;
    }
}

/// An SFTP session. It lives as long as the value does.
pub struct Sftp {
    raw: Arc<RawSftpSession>,
}

impl Sftp {
    /// Start SFTP on a logged-in connection.
    pub async fn open(connection: &ssh::Connection) -> Result<Self, Error> {
        let stream = connection.subsystem("sftp").await.map_err(Error::Open)?;
        Self::over(stream).await
    }

    /// Speak SFTP over an existing stream.
    pub async fn over<S>(stream: S) -> Result<Self, Error>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let raw = RawSftpSession::new(stream);
        raw.set_timeout(REQUEST_SECONDS);
        if raw.init().await?.version != VERSION {
            return Err(Error::Protocol);
        }
        Ok(Self { raw: Arc::new(raw) })
    }

    /// The directory the server starts in.
    pub async fn home(&self) -> Result<Vec<u8>, Error> {
        let names = self.raw.realpath(".").await?;
        let first = names.files.into_iter().next().ok_or(Error::Protocol)?;
        Ok(first.filename.into_bytes())
    }

    /// The content of a file, for one small enough to keep in memory. A link
    /// is followed; more than `most` bytes is refused.
    pub async fn read_small(&self, path: &[u8], most: usize) -> Result<Vec<u8>, Error> {
        let kind = self.raw.stat(path).await?.attrs;
        // Opening a pipe can hang the server.
        if kind.file_type() != russh_sftp::protocol::FileType::File {
            return Err(Error::NotAFile);
        }
        let opened = self
            .raw
            .open(
                path,
                russh_sftp::protocol::OpenFlags::READ,
                russh_sftp::protocol::FileAttributes::empty(),
            )
            .await?;
        let handle = self.close_later(opened.handle);
        let mut content = Vec::new();
        loop {
            let offset = content.len() as u64;
            match self
                .raw
                .read(handle.handle.clone(), offset, 32 * 1024)
                .await
            {
                Ok(data) if data.data.is_empty() => return Err(Error::Protocol),
                Ok(data) => content.extend_from_slice(&data.data),
                Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => break,
                Err(error) => return Err(error.into()),
            }
            if content.len() > most {
                return Err(Error::Protocol);
            }
        }
        handle.close().await?;
        Ok(content)
    }

    fn close_later(&self, handle: SftpHandle) -> OpenHandle {
        OpenHandle {
            raw: self.raw.clone(),
            handle,
            closed: false,
        }
    }
}

/// Closes a handle on the server however the work with it ends, without
/// making the caller wait for a server that may no longer answer.
struct OpenHandle {
    raw: Arc<RawSftpSession>,
    handle: SftpHandle,
    closed: bool,
}

impl OpenHandle {
    /// Close now, and hear whether the server could keep what was written.
    async fn close(mut self) -> Result<(), Error> {
        self.closed = true;
        self.raw.close(self.handle.clone()).await?;
        Ok(())
    }
}

impl Drop for OpenHandle {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let (raw, handle) = (self.raw.clone(), self.handle.clone());
            runtime.spawn(async move {
                let _ = raw.close(handle).await;
            });
        }
    }
}
