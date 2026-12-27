//! A russh server whose SFTP side lies, stalls and breaks off.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status,
    StatusCode,
};
use ssh::keygen::{self, KeyType};
use ssh::{Connection, HostCheck, Policy};
use tokio::net::TcpListener;
use transfer::{Cancel, Error, Existing, Sftp};

const SIZE: u64 = 200_000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lie {
    /// Honest, but never more than 1000 bytes in one answer.
    Short,
    /// The file ends before the size given.
    Ends,
    /// The file goes on after the size given.
    Grows,
    /// An error halfway.
    Fails,
    /// The connection is dropped halfway.
    Drops,
    /// No answer halfway.
    Stalls,
    NoSize,
    /// An answer longer than what was asked for.
    TooMuch,
    /// Names no file can be called, between good ones.
    BadNames,
    /// A directory that never ends.
    Endless,
    /// Answers without any name, for ever.
    Empty,
}

struct Files {
    lie: Lie,
    listed: u32,
}

fn status(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: String::new(),
    }
}

fn attributes(size: Option<u64>) -> FileAttributes {
    FileAttributes {
        size,
        permissions: Some(0o100_644),
        ..FileAttributes::default()
    }
}

/// The error type of the handler: a status code and a text.
struct Refusal(StatusCode, &'static str);

impl From<Refusal> for russh_sftp::server::StatusReply {
    fn from(refusal: Refusal) -> Self {
        Self::new(refusal.0).with_message(refusal.1)
    }
}

impl russh_sftp::server::Handler for Files {
    type Error = Refusal;

    fn unimplemented(&self) -> Self::Error {
        Refusal(StatusCode::OpUnsupported, "")
    }

    async fn stat(&mut self, id: u32, _path: SftpString) -> Result<Attrs, Self::Error> {
        let size = (self.lie != Lie::NoSize).then_some(SIZE);
        Ok(Attrs {
            id,
            attrs: attributes(size),
        })
    }

    async fn fstat(&mut self, id: u32, _handle: SftpHandle) -> Result<Attrs, Self::Error> {
        self.stat(id, "".into()).await
    }

    async fn open(
        &mut self,
        id: u32,
        _filename: SftpString,
        _flags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        Ok(Handle {
            id,
            handle: "file".to_owned().into(),
        })
    }

    async fn opendir(&mut self, id: u32, _path: SftpString) -> Result<Handle, Self::Error> {
        self.listed = 0;
        Ok(Handle {
            id,
            handle: "dir".to_owned().into(),
        })
    }

    async fn close(&mut self, id: u32, _handle: SftpHandle) -> Result<Status, Self::Error> {
        Ok(status(id))
    }

    async fn read(
        &mut self,
        id: u32,
        _handle: SftpHandle,
        offset: u64,
        length: u32,
    ) -> Result<Data, Self::Error> {
        let halfway = offset >= SIZE / 2;
        match self.lie {
            Lie::Fails if halfway => {
                return Err(Refusal(StatusCode::Failure, "bad\u{1b}[2Jdisk"));
            }
            Lie::Drops if halfway => panic!("dropping the connection, as the test wants"),
            Lie::Stalls if halfway => std::future::pending().await,
            _ => {}
        }
        let end = match self.lie {
            Lie::Ends => SIZE / 2,
            Lie::Grows => SIZE * 2,
            _ => SIZE,
        };
        if offset >= end {
            return Err(Refusal(StatusCode::Eof, ""));
        }
        let most = match self.lie {
            Lie::Short => 1000,
            Lie::TooMuch => length + 1,
            _ => length,
        };
        let count = u64::from(most).min(end - offset);
        let data = (offset..offset + count).map(byte).collect();
        Ok(Data { id, data })
    }

    async fn readdir(&mut self, id: u32, _handle: SftpHandle) -> Result<Name, Self::Error> {
        self.listed += 1;
        let file = |name: String| File {
            filename: name.into(),
            longname: String::new(),
            attrs: attributes(Some(1)),
        };
        let files = match (self.lie, self.listed) {
            (Lie::Empty, _) => Vec::new(),
            (Lie::Endless, round) => (0..1000).map(|n| file(format!("{round}-{n}"))).collect(),
            (_, 1) => [".", "..", "../up", "a/b", "/etc", "", "nul\0", "good"]
                .into_iter()
                .map(|name| file(name.to_owned()))
                .collect(),
            _ => return Err(Refusal(StatusCode::Eof, "")),
        };
        Ok(Name { id, files })
    }
}

fn byte(at: u64) -> u8 {
    (at % 251).to_le_bytes()[0]
}

struct Ssh {
    lie: Lie,
    channel: Option<Channel<Msg>>,
}

impl server::Handler for Ssh {
    type Error = russh::Error;

    async fn auth_password(&mut self, _user: &str, _password: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channel = Some(channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        match self.channel.take() {
            Some(stream) if name == "sftp" => {
                session.channel_success(channel)?;
                let files = Files {
                    lie: self.lie,
                    listed: 0,
                };
                russh_sftp::server::run(stream.into_stream(), files).await;
            }
            _ => session.channel_failure(channel)?,
        }
        Ok(())
    }
}

/// A logged-in SFTP session with a server that tells this lie.
async fn start(lie: Lie) -> (Connection, Sftp, PathBuf) {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let form = keygen::generate(KeyType::Ed25519, "test").expect("key");
    let mut config = server::Config::default();
    config.keys = vec![keygen::read_stored(&form.private).expect("key")];
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let handler = Ssh { lie, channel: None };
        if let Ok(running) = server::run_stream(config, stream, handler).await {
            let _ = running.await;
        }
    });
    let any = HostCheck::new(|_| true);
    let mut connection = Connection::open("127.0.0.1", port, Policy::Strict, any)
        .await
        .expect("connect");
    // The server takes any password.
    let password = format!("{}-{port}", std::process::id());
    connection
        .login_with_password("user", &password)
        .await
        .expect("login");
    let sftp = Sftp::open(&connection).await.expect("sftp");
    let dir = std::env::temp_dir().join(format!(
        "sftp-hostile-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).expect("dir");
    (connection, sftp, dir)
}

/// Download from a lying server; the outcome and what is left on disk.
async fn fetch(lie: Lie, cancel: &Cancel) -> (Result<u64, Error>, Vec<Vec<u8>>) {
    let (_connection, sftp, dir) = start(lie).await;
    let to = dir.join("file");
    let download = sftp.download(b"/file", &to, Existing::Refuse, cancel, |_| {});
    let out = tokio::time::timeout(Duration::from_secs(20), download)
        .await
        .expect("an end");
    let left = fs::read_dir(&dir)
        .expect("read")
        .map(|entry| fs::read(entry.expect("entry").path()).expect("file"))
        .collect();
    fs::remove_dir_all(&dir).expect("clean up");
    (out, left)
}

#[tokio::test]
async fn short_answers_still_give_the_whole_file() {
    let (out, left) = fetch(Lie::Short, &Cancel::default()).await;
    assert_eq!(out.expect("download"), SIZE);
    assert_eq!(left, [(0..SIZE).map(byte).collect::<Vec<_>>()]);
}

/// #137: a partial file is never reported as complete.
#[tokio::test]
async fn a_partial_file_is_an_error_and_is_removed() {
    for lie in [
        Lie::Ends,
        Lie::Grows,
        Lie::Fails,
        Lie::Drops,
        Lie::NoSize,
        Lie::TooMuch,
    ] {
        let (out, left) = fetch(lie, &Cancel::default()).await;
        assert!(left.is_empty(), "{lie:?} left {} files", left.len());
        let error = out.expect_err("an error");
        let right = match (lie, &error) {
            (Lie::Ends, Error::Incomplete { expected, received }) => {
                (*expected, *received) == (SIZE, SIZE / 2)
            }
            (Lie::Grows, Error::Changed { expected }) => *expected == SIZE,
            (Lie::Fails, Error::Server(text)) => text == "bad\u{fffd}[2Jdisk",
            (Lie::Drops, Error::Lost) => true,
            (Lie::NoSize, Error::NoSize) | (Lie::TooMuch, Error::Protocol) => true,
            _ => false,
        };
        assert!(right, "{lie:?}: {error:?}");
    }
}

#[tokio::test]
async fn cancel_does_not_wait_for_a_silent_server() {
    let cancel = Cancel::default();
    let later = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        later.cancel();
    });
    let started = std::time::Instant::now();
    let (out, left) = fetch(Lie::Stalls, &cancel).await;
    assert!(matches!(out, Err(Error::Cancelled)), "{out:?}");
    assert!(left.is_empty());
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn hostile_directories_are_cut_down() {
    let (_connection, sftp, _) = start(Lie::BadNames).await;
    let listing = sftp.list(b"/").await.expect("list");
    let names: Vec<_> = listing.entries.iter().map(|entry| &entry.name).collect();
    assert_eq!(names, [b"good"]);
    assert_eq!((listing.refused, listing.truncated), (5, false));

    let (_connection, sftp, _) = start(Lie::Endless).await;
    let listing = sftp.list(b"/").await.expect("list");
    assert!(listing.truncated);
    assert_eq!(listing.entries.len(), 100_000);

    let (_connection, sftp, _) = start(Lie::Empty).await;
    let out = sftp.list(b"/").await;
    assert!(matches!(out, Err(Error::Protocol)), "{out:?}");
}
