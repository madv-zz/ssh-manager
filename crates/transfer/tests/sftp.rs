//! SFTP against a real OpenSSH server (Linux only).
#![cfg(target_os = "linux")]

#[path = "../../ssh/tests/support/mod.rs"]
mod support;

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use ssh::{Connection, Policy};
use support::{Server, user};
use transfer::{Error, Kind, Sftp};

async fn session(options: &str) -> (Server, Connection) {
    let server = Server::start(options, ("ed25519", 0));
    let mut connection = Connection::open("127.0.0.1", server.port, Policy::Strict, server.trust())
        .await
        .expect("connect");
    connection
        .login_with_key(&user(), server.user_key("ed25519", 0))
        .await
        .expect("login");
    (server, connection)
}

/// A server with SFTP, and an empty directory on it.
async fn sftp() -> (Server, Connection, Sftp, PathBuf) {
    let (server, connection) = session("Subsystem sftp internal-sftp").await;
    let sftp = Sftp::open(&connection).await.expect("sftp");
    let there = server.dir.join("there");
    fs::create_dir(&there).expect("there");
    (server, connection, sftp, there)
}

fn bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

/// #135: connect and show a directory.
#[tokio::test]
async fn shows_a_directory() {
    let (_server, _connection, sftp, there) = sftp().await;
    fs::create_dir(there.join("zdir")).expect("dir");
    fs::write(there.join("b.txt"), b"hello").expect("file");
    fs::write(there.join(OsStr::from_bytes(b"caf\xe9")), b"").expect("not UTF-8");
    fs::write(there.join("esc\u{1b}[2J"), b"").expect("control characters");
    symlink("zdir", there.join("link")).expect("link");

    let listing = sftp.list(bytes(&there)).await.expect("list");
    assert_eq!((listing.refused, listing.truncated), (0, false));
    let shown: Vec<_> = listing
        .entries
        .iter()
        .map(|entry| (entry.name.clone(), entry.kind))
        .collect();
    assert_eq!(
        shown,
        [
            (b"zdir".to_vec(), Kind::Directory),
            (b"b.txt".to_vec(), Kind::File),
            (b"caf\xe9".to_vec(), Kind::File),
            (b"esc\x1b[2J".to_vec(), Kind::File),
            (b"link".to_vec(), Kind::Link),
        ]
    );
    assert_eq!(listing.entries[1].size, Some(5));
    assert!(listing.entries[1].modified.is_some());
    assert_eq!(listing.entries[3].label(), "esc\u{fffd}[2J");
    // A link to a directory can be entered.
    let inside = listing.entries[4].path_in(bytes(&there));
    assert!(sftp.list(&inside).await.expect("list").entries.is_empty());

    let home = sftp.home().await.expect("home");
    assert!(home.starts_with(b"/"), "{home:?}");
    let missing = sftp.list(bytes(&there.join("none"))).await;
    assert!(matches!(missing, Err(Error::NotFound)), "{missing:?}");
}

#[tokio::test]
async fn a_server_without_sftp_says_so() {
    let (_server, connection) = session("").await;
    let out = Sftp::open(&connection).await;
    assert!(matches!(out, Err(Error::Open(_))), "{:?}", out.err());
}
