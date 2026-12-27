//! SFTP against a real OpenSSH server (Linux only).
#![cfg(target_os = "linux")]

#[path = "../../ssh/tests/support/mod.rs"]
mod support;

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use aws_lc_rs::digest::{SHA256, digest};
use ssh::{Connection, Policy};
use support::{Server, user};
use transfer::{Cancel, Error, Existing, Kind, Progress, Sftp, destination_in};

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

/// A server with SFTP, and an empty directory on it and one here.
async fn sftp() -> (Server, Connection, Sftp, PathBuf, PathBuf) {
    let (server, connection) = session("Subsystem sftp internal-sftp").await;
    let sftp = Sftp::open(&connection).await.expect("sftp");
    let (there, here) = (server.dir.join("there"), server.dir.join("here"));
    fs::create_dir(&there).expect("there");
    fs::create_dir(&here).expect("here");
    (server, connection, sftp, there, here)
}

fn bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

/// Content in which a piece out of place is noticed.
fn content(length: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        })
        .collect()
}

fn names(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(directory)
        .expect("read")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

/// #135: connect and show a directory.
#[tokio::test]
async fn shows_a_directory() {
    let (_server, _connection, sftp, there, _here) = sftp().await;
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

/// #136: the same bytes arrive, with progress on the way. The sizes are around
/// the length of one request and of all requests that are on their way at once.
#[tokio::test]
async fn downloads_with_an_equal_checksum() {
    let (_server, _connection, sftp, there, here) = sftp().await;
    let chunk = 32 * 1024;
    for length in [0, 1, chunk - 1, chunk, chunk + 1, 16 * chunk, 3_000_001] {
        let name = format!("file-{length}");
        let data = content(length);
        fs::write(there.join(&name), &data).expect("write");
        let to = destination_in(&here, name.as_bytes()).expect("name");
        let mut seen = Vec::new();
        let size = sftp
            .download(
                bytes(&there.join(&name)),
                &to,
                Existing::Refuse,
                &Cancel::default(),
                |progress| seen.push(progress),
            )
            .await
            .expect("download");
        let got = fs::read(&to).expect("read");
        assert_eq!(size, length as u64);
        assert_eq!(
            digest(&SHA256, &got).as_ref(),
            digest(&SHA256, &data).as_ref()
        );
        let total = length as u64;
        assert_eq!(seen.first(), Some(&Progress { received: 0, total }));
        assert_eq!(
            seen.last(),
            Some(&Progress {
                received: total,
                total
            })
        );
        assert!(seen.is_sorted_by_key(|progress| progress.received));
        fs::remove_file(to).expect("remove");
    }
    assert_eq!(names(&here), [""; 0], "no .part files stay behind");
}

#[tokio::test]
async fn replaces_a_file_only_when_asked() {
    let (_server, _connection, sftp, there, here) = sftp().await;
    fs::write(there.join("f"), b"new").expect("write");
    fs::write(here.join("f"), b"old").expect("write");
    let fetch = |existing| {
        let (sftp, remote, to) = (&sftp, there.join("f"), here.join("f"));
        async move {
            sftp.download(bytes(&remote), &to, existing, &Cancel::default(), |_| {})
                .await
        }
    };
    let refused = fetch(Existing::Refuse).await;
    assert!(matches!(refused, Err(Error::Exists)), "{refused:?}");
    assert_eq!(fs::read(here.join("f")).expect("read"), b"old");
    fetch(Existing::Replace).await.expect("replace");
    assert_eq!(fs::read(here.join("f")).expect("read"), b"new");
    assert_eq!(names(&here), ["f"]);

    // A link in the way is not written through.
    symlink(here.join("elsewhere"), here.join("g")).expect("link");
    let out = sftp
        .download(
            bytes(&there.join("f")),
            &here.join("g"),
            Existing::Refuse,
            &Cancel::default(),
            |_| {},
        )
        .await;
    assert!(matches!(out, Err(Error::Exists)), "{out:?}");
    assert_eq!(names(&here), ["f", "g"]);
}

/// #137: cancelled halfway, nothing stays and the session still works.
#[tokio::test]
async fn a_cancelled_download_leaves_nothing() {
    let (_server, _connection, sftp, there, here) = sftp().await;
    fs::write(there.join("f"), content(4_000_000)).expect("write");
    let cancel = Cancel::default();
    let mut most = 0;
    let out = sftp
        .download(
            bytes(&there.join("f")),
            &here.join("f"),
            Existing::Refuse,
            &cancel,
            |progress| {
                most = progress.received;
                if progress.received > 0 {
                    assert!(!here.join("f").exists(), "not there before it is whole");
                    cancel.cancel();
                }
            },
        )
        .await;
    assert!(matches!(out, Err(Error::Cancelled)), "{out:?}");
    assert!(most > 0 && most < 4_000_000, "{most}");
    assert_eq!(names(&here), [""; 0]);
    assert!(sftp.list(bytes(&there)).await.is_ok());

    // Dropping the future cleans up as well.
    let (to, remote, fresh) = (here.join("f"), there.join("f"), Cancel::default());
    let started = tokio::sync::Notify::new();
    let download = sftp.download(bytes(&remote), &to, Existing::Refuse, &fresh, |progress| {
        if progress.received > 0 {
            started.notify_one();
        }
    });
    tokio::select! {
        biased;
        () = started.notified() => {}
        out = download => panic!("finished first: {out:?}"),
    }
    assert_eq!(names(&here), [""; 0]);
}

#[tokio::test]
async fn says_why_a_file_cannot_be_fetched() {
    let (_server, _connection, sftp, there, here) = sftp().await;
    fs::write(there.join("secret"), b"x").expect("write");
    fs::set_permissions(there.join("secret"), fs::Permissions::from_mode(0o0)).expect("chmod");
    fs::create_dir(there.join("dir")).expect("dir");
    let pipe = Command::new("mkfifo").arg(there.join("pipe")).status();
    assert!(pipe.expect("mkfifo").success());

    let mut outcomes = Vec::new();
    for name in ["none", "secret", "dir", "pipe"] {
        let out = sftp
            .download(
                bytes(&there.join(name)),
                &here.join(name),
                Existing::Refuse,
                &Cancel::default(),
                |_| {},
            )
            .await;
        outcomes.push(out.expect_err(name));
    }
    assert!(
        matches!(
            outcomes.as_slice(),
            [
                Error::NotFound,
                Error::Denied,
                Error::NotAFile,
                Error::NotAFile
            ]
        ),
        "{outcomes:?}"
    );
    let nowhere = sftp
        .download(
            bytes(&there.join("secret")),
            &here.join("no/such/dir"),
            Existing::Refuse,
            &Cancel::default(),
            |_| {},
        )
        .await;
    assert!(nowhere.is_err());
    assert_eq!(names(&here), [""; 0]);
}

async fn send(sftp: &Sftp, from: &Path, to: &Path, existing: Existing) -> Result<u64, Error> {
    let cancel = Cancel::default();
    sftp.upload(from, bytes(to), existing, &cancel, |_| {})
        .await
}

/// #138: the same bytes arrive, with progress on the way.
#[tokio::test]
async fn uploads_with_an_equal_checksum() {
    let (_server, _connection, sftp, there, here) = sftp().await;
    let chunk = 32 * 1024;
    for length in [0, 1, chunk - 1, chunk, chunk + 1, 16 * chunk, 3_000_001] {
        let name = format!("file-{length}");
        let data = content(length);
        fs::write(here.join(&name), &data).expect("write");
        let mut seen = Vec::new();
        let size = sftp
            .upload(
                &here.join(&name),
                bytes(&there.join(&name)),
                Existing::Refuse,
                &Cancel::default(),
                |progress| seen.push(progress),
            )
            .await
            .expect("upload");
        let got = fs::read(there.join(&name)).expect("read");
        assert_eq!(size, length as u64);
        assert_eq!(
            digest(&SHA256, &got).as_ref(),
            digest(&SHA256, &data).as_ref()
        );
        let total = length as u64;
        assert_eq!(seen.first(), Some(&Progress { received: 0, total }));
        assert_eq!(
            seen.last(),
            Some(&Progress {
                received: total,
                total
            })
        );
        assert_eq!(names(&there), [name.as_str()], "no .part files stay behind");
        fs::remove_file(there.join(&name)).expect("remove");
    }
}

#[tokio::test]
async fn uploading_replaces_a_file_only_when_asked() {
    let (_server, _connection, sftp, there, here) = sftp().await;
    let from = here.join("f");
    fs::write(&from, b"new").expect("write");
    fs::write(there.join("f"), b"old").expect("write");
    fs::set_permissions(there.join("f"), fs::Permissions::from_mode(0o666)).expect("chmod");

    let out = send(&sftp, &from, &there.join("f"), Existing::Refuse).await;
    assert!(matches!(out, Err(Error::Exists)), "{out:?}");
    assert_eq!(fs::read(there.join("f")).expect("read"), b"old");

    send(&sftp, &from, &there.join("f"), Existing::Replace)
        .await
        .expect("replace");
    assert_eq!(fs::read(there.join("f")).expect("read"), b"new");
    let mode = fs::metadata(there.join("f")).expect("there").permissions();
    assert_eq!(mode.mode() & 0o777, 0o666, "kept, whatever the umask");

    // A link or directory in the way is neither written through nor replaced.
    fs::write(there.join("target"), b"keep").expect("write");
    symlink("target", there.join("link")).expect("link");
    symlink("nowhere", there.join("dangling")).expect("link");
    fs::create_dir(there.join("dir")).expect("dir");
    for name in ["link", "dangling", "dir"] {
        for existing in [Existing::Refuse, Existing::Replace] {
            let out = send(&sftp, &from, &there.join(name), existing).await;
            let right = match existing {
                Existing::Refuse => matches!(out, Err(Error::Exists)),
                Existing::Replace => matches!(out, Err(Error::NotAFile)),
            };
            assert!(right, "{name} {existing:?}: {out:?}");
        }
    }
    assert_eq!(fs::read(there.join("target")).expect("read"), b"keep");
    assert_eq!(names(&there), ["dangling", "dir", "f", "link", "target"]);
}

#[tokio::test]
async fn only_the_picked_ordinary_file_is_sent() {
    let (_server, _connection, sftp, there, here) = sftp().await;
    fs::write(here.join("secret"), b"x").expect("write");
    symlink("secret", here.join("link")).expect("link");
    let pipe = Command::new("mkfifo").arg(here.join("pipe")).status();
    assert!(pipe.expect("mkfifo").success());
    for name in ["link", "pipe", "."] {
        let out = send(&sftp, &here.join(name), &there.join("f"), Existing::Refuse).await;
        assert!(matches!(out, Err(Error::NotAFile)), "{name}: {out:?}");
    }
    assert_eq!(names(&there), [""; 0]);
}

/// #140: a new name in the same directory, never over something else.
#[tokio::test]
async fn renames_without_overwriting() {
    let (_server, _connection, sftp, there, _here) = sftp().await;
    fs::write(there.join("a"), b"a").expect("write");
    fs::write(there.join("b"), b"b").expect("write");
    fs::create_dir(there.join("empty")).expect("dir");
    symlink("nowhere", there.join("dangling")).expect("link");
    let a = there.join("a");
    for taken in ["b", "empty", "dangling", "a"] {
        let out = sftp.rename(bytes(&a), taken.as_bytes()).await;
        assert!(matches!(out, Err(Error::Exists)), "{taken}: {out:?}");
    }
    for bad in ["../up", "x/y", "..", ""] {
        let out = sftp.rename(bytes(&a), bad.as_bytes()).await;
        assert!(matches!(out, Err(Error::UnsafeName)), "{bad}: {out:?}");
    }
    let new = sftp.rename(bytes(&a), b"c").await.expect("rename");
    assert_eq!(new, bytes(&there.join("c")));
    // The link itself moves, not what it points to.
    let link = there.join("dangling");
    sftp.rename(bytes(&link), b"moved").await.expect("rename");
    assert!(there.join("moved").is_symlink());
    assert_eq!(names(&there), ["b", "c", "empty", "moved"]);
    assert_eq!(fs::read(there.join("b")).expect("read"), b"b");
}

/// #140: one thing at a time, and never through a link.
#[tokio::test]
async fn removes_only_what_was_named() {
    let (_server, _connection, sftp, there, _here) = sftp().await;
    fs::create_dir(there.join("full")).expect("dir");
    fs::write(there.join("full/keep"), b"x").expect("write");
    fs::create_dir(there.join("empty")).expect("dir");
    fs::write(there.join("file"), b"x").expect("write");
    symlink("full", there.join("link")).expect("link");

    let full = sftp
        .removal(bytes(&there.join("full")))
        .await
        .expect("full");
    assert_eq!(full.kind(), Kind::Directory);
    let out = sftp.remove(full).await;
    assert!(matches!(out, Err(Error::NotEmpty)), "{out:?}");

    let mut through = bytes(&there.join("link")).to_vec();
    through.push(b'/');
    let out = sftp.removal(&through).await;
    assert!(matches!(out, Err(Error::UnsafeName)), "{out:?}");

    for (name, kind) in [
        ("link", Kind::Link),
        ("file", Kind::File),
        ("empty", Kind::Directory),
    ] {
        let removal = sftp.removal(bytes(&there.join(name))).await.expect(name);
        assert_eq!(removal.kind(), kind);
        assert!(removal.label().ends_with(name));
        assert!(there.join(name).symlink_metadata().is_ok(), "not yet");
        sftp.remove(removal).await.expect(name);
    }
    assert_eq!(names(&there), ["full"]);
    assert_eq!(names(&there.join("full")), ["keep"]);
    let missing = sftp.removal(bytes(&there.join("file"))).await;
    assert!(matches!(missing, Err(Error::NotFound)), "{missing:?}");
}
