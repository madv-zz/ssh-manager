//! Sending, renaming and removing with an SFTP server that lies, stalls,
//! breaks off and lacks things. It keeps a note of everything asked of it.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh_sftp::extensions;
use russh_sftp::protocol::{
    Attrs, FileAttributes, Handle, OpenFlags, Packet, SftpHandle, SftpString, Status, StatusCode,
};
use russh_sftp::server::StatusReply;
use transfer::{Cancel, Error, Existing, Kind, Sftp};

const SIZE: usize = 2_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Lie {
    #[default]
    Honest,
    /// Errors halfway.
    WriteFails,
    /// No answer halfway.
    Stalls,
    /// The connection is dropped halfway.
    Drops,
    /// Says less arrived than was sent.
    Short,
    CloseFails,
    /// No `posix-rename` or `fsync`.
    NoExtensions,
    RenameFails,
    /// The exclusive create fails.
    PartTaken,
    /// What was a file is a directory the second time.
    Swaps,
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn add(&self, what: String) {
        self.0.lock().expect("log").push(what);
    }

    fn all(&self) -> Vec<String> {
        self.0.lock().expect("log").clone()
    }

    fn has(&self, start: &str) -> bool {
        self.all().iter().any(|line| line.starts_with(start))
    }
}

struct Files {
    lie: Lie,
    log: Log,
    /// Whether something has the name `/d/file`.
    there: bool,
    looked: u32,
    written: u64,
}

fn refuse(code: StatusCode) -> StatusReply {
    StatusReply::new(code)
}

fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: String::new(),
    }
}

fn text(string: &SftpString) -> String {
    String::from_utf8_lossy(string.as_ref()).into_owned()
}

impl russh_sftp::server::Handler for Files {
    type Error = StatusReply;

    fn unimplemented(&self) -> Self::Error {
        refuse(StatusCode::OpUnsupported)
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        self.looked += 1;
        if !self.there || text(&path) != "/d/file" {
            return Err(refuse(StatusCode::NoSuchFile));
        }
        let mode = if self.lie == Lie::Swaps && self.looked > 1 {
            0o040_755
        } else {
            0o100_640
        };
        let attrs = FileAttributes {
            permissions: Some(mode),
            ..FileAttributes::empty()
        };
        Ok(Attrs { id, attrs })
    }

    async fn open(
        &mut self,
        id: u32,
        filename: SftpString,
        flags: OpenFlags,
        attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        let exclusive = flags.contains(OpenFlags::CREATE | OpenFlags::EXCLUDE);
        let mode = attrs.permissions.unwrap_or(0);
        self.log
            .add(format!("open {} {exclusive} {mode:o}", text(&filename)));
        if self.lie == Lie::PartTaken {
            return Err(refuse(StatusCode::Failure));
        }
        Ok(Handle {
            id,
            handle: "file".to_owned().into(),
        })
    }

    async fn write(
        &mut self,
        id: u32,
        _handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, Self::Error> {
        if offset >= SIZE as u64 / 2 {
            match self.lie {
                Lie::WriteFails => return Err(refuse(StatusCode::Failure)),
                Lie::Stalls => std::future::pending().await,
                Lie::Drops => panic!("dropping the connection, as the test wants"),
                _ => {}
            }
        }
        self.written = self.written.max(offset + data.len() as u64);
        Ok(ok(id))
    }

    async fn fstat(&mut self, id: u32, _handle: SftpHandle) -> Result<Attrs, Self::Error> {
        let short = u64::from(self.lie == Lie::Short);
        let attrs = FileAttributes {
            size: Some(self.written - short),
            ..FileAttributes::empty()
        };
        Ok(Attrs { id, attrs })
    }

    async fn fsetstat(
        &mut self,
        id: u32,
        _handle: SftpHandle,
        attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        let mode = attrs.permissions.unwrap_or(0);
        self.log.add(format!("chmod {mode:o}"));
        Ok(ok(id))
    }

    async fn close(&mut self, id: u32, _handle: SftpHandle) -> Result<Status, Self::Error> {
        self.log.add("close".to_owned());
        if self.lie == Lie::CloseFails {
            return Err(refuse(StatusCode::Failure));
        }
        Ok(ok(id))
    }

    async fn rename(
        &mut self,
        id: u32,
        oldpath: SftpString,
        newpath: SftpString,
    ) -> Result<Status, Self::Error> {
        self.log
            .add(format!("rename {} {}", text(&oldpath), text(&newpath)));
        if self.lie == Lie::RenameFails {
            return Err(refuse(StatusCode::Failure));
        }
        Ok(ok(id))
    }

    async fn extended(
        &mut self,
        id: u32,
        request: String,
        _data: Vec<u8>,
    ) -> Result<Packet, Self::Error> {
        if self.lie == Lie::NoExtensions {
            return Err(refuse(StatusCode::OpUnsupported));
        }
        self.log.add(request);
        Ok(Packet::Status(ok(id)))
    }

    async fn remove(&mut self, id: u32, filename: SftpString) -> Result<Status, Self::Error> {
        self.log.add(format!("remove {}", text(&filename)));
        Ok(ok(id))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, Self::Error> {
        self.log.add(format!("rmdir {}", text(&path)));
        Ok(ok(id))
    }
}

async fn start(lie: Lie, there: bool) -> (Sftp, Log) {
    let (near, far) = tokio::io::duplex(1 << 16);
    let log = Log::default();
    let files = Files {
        lie,
        log: log.clone(),
        there,
        looked: 0,
        written: 0,
    };
    russh_sftp::server::run(far, files).await;
    (Sftp::over(near).await.expect("sftp"), log)
}

fn source() -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "sftp-upload-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&path, vec![7; SIZE]).expect("write");
    path
}

async fn send(sftp: &Sftp, existing: Existing, cancel: &Cancel) -> Result<u64, Error> {
    let from = source();
    let upload = sftp.upload(&from, b"/d/file", existing, cancel, |_| {});
    let out = tokio::time::timeout(Duration::from_secs(20), upload)
        .await
        .expect("an end");
    fs::remove_file(from).expect("clean up");
    out
}

/// Removal of the part file happens on its own, shortly after.
async fn part_is_removed(log: &Log) {
    for _ in 0..200 {
        if log.has("remove /d/.upload-") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the part file stayed: {:?}", log.all());
}

#[tokio::test]
async fn writes_elsewhere_and_renames_at_the_end() {
    let (sftp, log) = start(Lie::Honest, false).await;
    let out = send(&sftp, Existing::Refuse, &Cancel::default()).await;
    assert_eq!(out.expect("upload"), SIZE as u64);
    let all = log.all();
    assert!(all[0].starts_with("open /d/.upload-"), "{all:?}");
    assert!(all[0].contains(".part true "), "exclusive: {all:?}");
    assert_eq!(all[1..3], [extensions::FSYNC, "close"]);
    assert!(all[3].starts_with("rename /d/.upload-") && all[3].ends_with(" /d/file"));
    assert!(!log.has("remove"));
}

/// The destination is never touched when anything goes wrong on the way.
#[tokio::test]
async fn a_failed_upload_never_gets_the_name() {
    for lie in [Lie::WriteFails, Lie::Short, Lie::CloseFails, Lie::Drops] {
        let (sftp, log) = start(lie, false).await;
        let error = send(&sftp, Existing::Refuse, &Cancel::default())
            .await
            .expect_err("an error");
        let right = match (lie, &error) {
            (Lie::WriteFails | Lie::CloseFails, Error::Server(_)) | (Lie::Drops, Error::Lost) => {
                true
            }
            (Lie::Short, Error::Incomplete { expected, received }) => {
                (*expected, *received) == (SIZE as u64, SIZE as u64 - 1)
            }
            _ => false,
        };
        assert!(right, "{lie:?}: {error:?}");
        assert!(!log.has("rename"), "{lie:?}: {:?}", log.all());
        // With the connection gone nothing can be removed any more.
        if lie != Lie::Drops {
            part_is_removed(&log).await;
        }
    }
}

#[tokio::test]
async fn cancel_does_not_wait_for_a_silent_server() {
    let (sftp, log) = start(Lie::Stalls, false).await;
    let cancel = Cancel::default();
    let later = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        later.cancel();
    });
    let out = send(&sftp, Existing::Refuse, &cancel).await;
    assert!(matches!(out, Err(Error::Cancelled)), "{out:?}");
    assert!(!log.has("rename"));
}

#[tokio::test]
async fn cancel_halfway_removes_the_part() {
    let (sftp, log) = start(Lie::Honest, false).await;
    let cancel = Cancel::default();
    let from = source();
    let out = sftp
        .upload(&from, b"/d/file", Existing::Refuse, &cancel, |progress| {
            if progress.received > 0 {
                cancel.cancel();
            }
        })
        .await;
    fs::remove_file(from).expect("clean up");
    assert!(matches!(out, Err(Error::Cancelled)), "{out:?}");
    part_is_removed(&log).await;
    assert!(!log.has("rename"));
}

#[tokio::test]
async fn a_taken_part_name_is_left_alone() {
    let (sftp, log) = start(Lie::PartTaken, false).await;
    let out = send(&sftp, Existing::Refuse, &Cancel::default()).await;
    assert!(out.is_err());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!log.has("remove"), "{:?}", log.all());
}

#[tokio::test]
async fn replacing_needs_a_rename_in_one_step() {
    let (sftp, log) = start(Lie::Honest, true).await;
    let out = send(&sftp, Existing::Refuse, &Cancel::default()).await;
    assert!(matches!(out, Err(Error::Exists)), "{out:?}");
    assert!(log.all().is_empty(), "nothing was sent: {:?}", log.all());

    send(&sftp, Existing::Replace, &Cancel::default())
        .await
        .expect("replace");
    assert!(log.has("chmod 640"), "{:?}", log.all());
    assert!(log.has(extensions::POSIX_RENAME));

    let (sftp, log) = start(Lie::NoExtensions, true).await;
    let out = send(&sftp, Existing::Replace, &Cancel::default()).await;
    assert!(matches!(out, Err(Error::CannotReplace)), "{out:?}");
    part_is_removed(&log).await;
    assert!(!log.has("remove /d/file"), "{:?}", log.all());

    // Without fsync a new file still arrives.
    let (sftp, _) = start(Lie::NoExtensions, false).await;
    send(&sftp, Existing::Refuse, &Cancel::default())
        .await
        .expect("upload");
}

#[tokio::test]
async fn a_failed_rename_removes_the_part() {
    let (sftp, log) = start(Lie::RenameFails, false).await;
    let out = send(&sftp, Existing::Refuse, &Cancel::default()).await;
    assert!(matches!(out, Err(Error::Server(_))), "{out:?}");
    part_is_removed(&log).await;
}

#[tokio::test]
async fn what_changed_since_it_was_shown_is_not_removed() {
    let (sftp, log) = start(Lie::Swaps, true).await;
    let removal = sftp.removal(b"/d/file").await.expect("found");
    assert_eq!(removal.kind(), Kind::File);
    let out = sftp.remove(removal).await;
    assert!(matches!(out, Err(Error::Replaced)), "{out:?}");
    assert!(log.all().is_empty(), "{:?}", log.all());
}
