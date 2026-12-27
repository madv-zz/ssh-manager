mod common;

use std::fs;
use std::path::PathBuf;

use common::{Dir, key, read};
use sessionlog::{Error, LogKey, MAX_CHUNK, Reader, State, Writer, list, summary};

fn made(dir: &Dir, key: &LogKey, pieces: &[&[u8]], finish: bool) -> PathBuf {
    let mut writer = Writer::create(&dir.0, key, "router-a.example", 1000).expect("create");
    for piece in pieces {
        writer.write(1001, piece).expect("write");
    }
    let path = writer.path().to_owned();
    if finish {
        writer.finish(1002).expect("finish");
    }
    path
}

/// Where each record starts, and the end of the file.
fn boundaries(bytes: &[u8]) -> Vec<usize> {
    let mut at = 42;
    let mut all = vec![at];
    while at < bytes.len() {
        at += 4 + u32::from_be_bytes(bytes[at..at + 4].try_into().expect("length")) as usize;
        all.push(at);
    }
    all
}

#[test]
fn what_is_written_comes_back_and_nothing_is_readable_on_disk() {
    let dir = Dir::new("roundtrip");
    let key = key();
    let large = vec![b'x'; MAX_CHUNK * 2 + 5];
    let path = made(&dir, &key, &[b"first secret-marker\r\n", b"", &large], true);

    let (out, state) = read(&path, &key);
    assert_eq!(state, State::Complete);
    assert_eq!(
        out,
        [b"first secret-marker\r\n".as_slice(), &large].concat()
    );
    let raw = fs::read(&path).expect("raw");
    for clear in [b"secret-marker".as_slice(), b"router-a", b"xxxxxxxxxxxx"] {
        assert!(!raw.windows(clear.len()).any(|w| w == clear));
    }
    assert!(!path.to_str().expect("path").contains("router"));

    let summary = summary(&path, &key).expect("summary");
    assert_eq!(summary.host, "router-a.example");
    assert_eq!((summary.started, summary.last), (1000, 1002));
    assert_eq!(summary.state, State::Complete);
    // Only the log itself is left; no lock and no temporary file.
    assert_eq!(fs::read_dir(&dir.0).expect("dir").count(), 1);
}

#[test]
fn another_key_opens_nothing() {
    let dir = Dir::new("otherkey");
    let first = key();
    let path = made(&dir, &first, &[b"text"], true);
    assert!(matches!(
        Reader::open(&path, &key()),
        Err(Error::Unreadable)
    ));
    let again = LogKey::from_bytes(first.bytes()).expect("stored key");
    assert_eq!(read(&path, &again).0, b"text");
    assert!(LogKey::from_bytes(&[0; 31]).is_none());
}

#[test]
fn a_cut_at_any_byte_gives_a_prefix_that_is_not_complete() {
    let dir = Dir::new("cut");
    let key = key();
    let path = made(&dir, &key, &[b"one ", b"two ", b"three"], true);
    let whole = fs::read(&path).expect("raw");
    let starts = boundaries(&whole);
    for length in 0..whole.len() {
        fs::write(&path, &whole[..length]).expect("cut");
        let Ok(mut reader) = Reader::open(&path, &key) else {
            assert!(length < starts[1], "{length}");
            continue;
        };
        let mut out = Vec::new();
        while let Some((_, piece)) = reader.next_output().expect("read") {
            out.extend_from_slice(&piece);
        }
        assert!(b"one two three".starts_with(&out), "{length}");
        assert_eq!(reader.state(), Some(State::Unfinished), "{length}");
        let found = summary(&path, &key).expect("summary");
        assert_eq!(found.state, State::Unfinished, "{length}");
    }
}

#[test]
fn a_changed_byte_never_passes() {
    let dir = Dir::new("flip");
    let key = key();
    let path = made(&dir, &key, &[b"one ", b"two"], true);
    let whole = fs::read(&path).expect("raw");
    for at in 0..whole.len() {
        let mut changed = whole.clone();
        changed[at] ^= 1;
        fs::write(&path, &changed).expect("change");
        let Ok(mut reader) = Reader::open(&path, &key) else {
            continue;
        };
        let mut out = Vec::new();
        while let Some((_, piece)) = reader.next_output().expect("read") {
            out.extend_from_slice(&piece);
        }
        assert!(b"one two".starts_with(&out), "{at}");
        assert_ne!(reader.state(), Some(State::Complete), "{at}");
    }
}

#[test]
fn records_cannot_be_moved_dropped_repeated_or_borrowed() {
    let dir = Dir::new("splice");
    let key = key();
    let path = made(&dir, &key, &[b"aaaa", b"bbbb", b"cccc"], true);
    let other = made(&dir, &key, &[b"aaaa", b"XXXX", b"cccc"], true);
    let whole = fs::read(&path).expect("raw");
    let donor = fs::read(&other).expect("raw");
    let at = boundaries(&whole);
    // 0 start, 1 a, 2 b, 3 c, 4 end.
    let record = |from: &[u8], n: usize| from[at[n]..at[n + 1]].to_vec();
    let build = |order: &[Vec<u8>]| [whole[..42].to_vec(), order.concat()].concat();
    let r = |n| record(&whole, n);
    let cases = [
        ("swapped", vec![r(0), r(2), r(1), r(3), r(4)]),
        ("dropped", vec![r(0), r(1), r(3), r(4)]),
        ("repeated", vec![r(0), r(1), r(1), r(2), r(3), r(4)]),
        ("borrowed", vec![r(0), r(1), record(&donor, 2), r(3), r(4)]),
        ("after the end", vec![r(0), r(1), r(2), r(3), r(4), r(3)]),
    ];
    for (what, order) in cases {
        fs::write(&path, build(&order)).expect("build");
        let (out, state) = read(&path, &key);
        assert_eq!(state, State::Damaged, "{what}");
        assert!(b"aaaabbbbcccc".starts_with(&out), "{what}");
    }
}

#[test]
fn a_crash_leaves_a_readable_unfinished_log() {
    let dir = Dir::new("crash");
    let key = key();
    let path = made(&dir, &key, &[b"before the crash"], false);
    // Half a record, as a write that did not finish.
    let mut bytes = fs::read(&path).expect("raw");
    bytes.extend_from_slice(&[0, 0, 0, 80, 1, 2, 3]);
    fs::write(&path, bytes).expect("half");
    assert_eq!(
        read(&path, &key),
        (b"before the crash".to_vec(), State::Unfinished)
    );
    let found = summary(&path, &key).expect("summary");
    assert_eq!((found.last, found.state), (1001, State::Unfinished));
}

#[test]
fn a_list_leaves_other_files_alone() {
    let dir = Dir::new("list");
    let key = key();
    let path = made(&dir, &key, &[b"text"], true);
    fs::write(dir.0.join("notes.txt"), "mine").expect("notes");
    let foreign = dir.0.join(format!("{}.smlog", "0".repeat(32)));
    fs::write(&foreign, "not a log").expect("foreign");
    let listing = list(&dir.0, &key).expect("list");
    assert_eq!(listing.logs.len(), 1);
    assert_eq!(listing.logs[0].path, path);
    assert_eq!(listing.unreadable, [foreign]);
    assert!(
        list(&dir.0.join("missing"), &key)
            .expect("none")
            .logs
            .is_empty()
    );
}

#[cfg(unix)]
#[test]
fn only_the_owner_can_read() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new("modes");
    let logs = dir.0.join("logs");
    let writer = Writer::create(&logs, &key(), "h", 1).expect("create");
    let mode =
        |path: &std::path::Path| fs::metadata(path).expect("meta").permissions().mode() & 0o777;
    assert_eq!(mode(&logs), 0o700);
    assert_eq!(mode(writer.path()), 0o600);
}
