mod common;

use std::fs;
use std::num::NonZeroU32;
use std::path::PathBuf;

use common::{Dir, key};
use sessionlog::{DEFAULT_DAYS, Error, LogKey, State, Writer, export, list, prune, summary};
use termscreen::Terminal;

const DAY: u64 = 86_400;

fn made(dir: &Dir, key: &LogKey, time: u64, output: &[u8]) -> PathBuf {
    let mut writer = Writer::create(&dir.0, key, "host.example", time).expect("create");
    writer.write(time, output).expect("write");
    let path = writer.path().to_owned();
    writer.finish(time).expect("finish");
    path
}

/// The export without its first line.
fn text(path: &std::path::Path) -> String {
    let all = fs::read_to_string(path).expect("text");
    let rest = all.strip_prefix(sessionlog::EXPORT_HEADER);
    rest.expect("header").to_owned()
}

#[test]
fn only_old_logs_of_this_key_are_removed() {
    let dir = Dir::new("prune");
    let (key, other) = (key(), key());
    let now = 1000 * DAY;
    let old = made(&dir, &key, now - 90 * DAY - 1, b"old");
    let edge = made(&dir, &key, now - 90 * DAY, b"edge");
    let future = made(&dir, &key, now + DAY, b"clock was ahead");
    let foreign = made(&dir, &other, 1, b"another key");
    let notes = dir.0.join("notes.smlog");
    fs::write(&notes, "mine").expect("notes");
    let named = dir.0.join(format!("{}.smlog", "a".repeat(32)));
    fs::write(&named, "also mine").expect("named");

    let pruned = prune(&dir.0, &key, now, DEFAULT_DAYS).expect("prune");
    assert_eq!(pruned.removed, std::slice::from_ref(&old));
    assert_eq!(pruned.unreadable.len(), 2);
    assert!(!old.exists());
    for kept in [&edge, &future, &foreign, &notes, &named] {
        assert!(kept.exists(), "{}", kept.display());
    }
}

#[cfg(unix)]
#[test]
fn a_link_is_not_followed() {
    let dir = Dir::new("link");
    let elsewhere = Dir::new("elsewhere");
    let key = key();
    let target = made(&elsewhere, &key, 1, b"old");
    let link = dir.0.join(target.file_name().expect("name"));
    std::os::unix::fs::symlink(&target, &link).expect("link");
    let pruned = prune(&dir.0, &key, 1000 * DAY, DEFAULT_DAYS).expect("prune");
    assert!(pruned.removed.is_empty() && target.exists() && link.exists());
}

#[test]
fn a_running_log_stays_and_a_crashed_one_goes() {
    let dir = Dir::new("running");
    let key = key();
    let mut writer = Writer::create(&dir.0, &key, "h", 1).expect("create");
    writer.write(1, b"idle for a long time").expect("write");
    let path = writer.path().to_owned();
    let day = NonZeroU32::MIN;

    let pruned = prune(&dir.0, &key, 10 * DAY, day).expect("prune");
    assert_eq!(pruned.running, std::slice::from_ref(&path));
    assert!(path.exists());
    drop(writer);

    // As after a crash: the lock file is still there, but nothing holds it.
    fs::write(path.with_extension("lock"), "").expect("stale");
    let pruned = prune(&dir.0, &key, 10 * DAY, day).expect("prune");
    assert_eq!(pruned.removed, [path]);
    assert_eq!(fs::read_dir(&dir.0).expect("dir").count(), 0);
}

#[test]
fn export_is_plain_new_and_private() {
    let dir = Dir::new("export");
    let key = key();
    let log = made(&dir, &key, 1, b"\x1b[31mError:\x1b[0m no\r\n");
    let to = dir.0.join("out.txt");

    assert_eq!(export(&log, &key, &to).expect("export"), State::Complete);
    assert_eq!(text(&to), "Error: no\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&to).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    fs::write(&to, "keep me").expect("other");
    let again = export(&log, &key, &to);
    assert!(
        matches!(again, Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists)
    );
    assert_eq!(fs::read_to_string(&to).expect("text"), "keep me");

    // A wrong key makes no file at all.
    let none = dir.0.join("none.txt");
    assert!(export(&log, &common::key(), &none).is_err());
    assert!(!none.exists());

    // A cut log exports what there is and says so.
    let bytes = fs::read(&log).expect("raw");
    fs::write(&log, &bytes[..bytes.len() - 1]).expect("cut");
    let part = dir.0.join("part.txt");
    assert_eq!(
        export(&log, &key, &part).expect("export"),
        State::Unfinished
    );
    assert_eq!(text(&part), "Error: no\n");
}

#[test]
fn a_log_with_a_damaged_end_is_listed_as_damaged_and_ages_out() {
    let dir = Dir::new("damaged");
    let (key, other) = (key(), key());
    let damage = |path: &PathBuf| {
        let mut bytes = fs::read(path).expect("raw");
        *bytes.last_mut().expect("byte") ^= 1;
        fs::write(path, bytes).expect("damage");
    };
    let write = |key: &LogKey| {
        let mut writer = Writer::create(&dir.0, key, "h", DAY).expect("create");
        writer.write(2 * DAY, b"kept part").expect("write");
        let path = writer.path().to_owned();
        (writer, path)
    };
    let (writer, broken) = write(&key);
    writer.finish(3 * DAY).expect("finish");
    let (writer, foreign) = write(&other);
    writer.finish(3 * DAY).expect("finish");
    let (running, live) = write(&key);
    for path in [&broken, &foreign, &live] {
        damage(path);
    }

    let listing = list(&dir.0, &key).expect("list");
    assert_eq!(listing.unreadable, std::slice::from_ref(&foreign));
    assert_eq!(listing.logs.len(), 2);
    let found = summary(&broken, &key).expect("summary");
    assert_eq!((found.last, found.state), (2 * DAY, State::Damaged));

    // Not yet old by its last good record.
    let day = NonZeroU32::MIN;
    let pruned = prune(&dir.0, &key, 3 * DAY, day).expect("prune");
    assert!(pruned.removed.is_empty());
    let pruned = prune(&dir.0, &key, 10 * DAY, day).expect("prune");
    assert_eq!(pruned.removed, std::slice::from_ref(&broken));
    assert_eq!(pruned.running, std::slice::from_ref(&live));
    assert!(foreign.exists() && live.exists());
    drop(running);
}

#[test]
fn the_export_hides_no_more_than_the_screen() {
    let dir = Dir::new("screen");
    let key = key();
    for code in 0x80..=0x9f_u32 {
        let c = char::from_u32(code).expect("C1");
        // As an introducer, and inside a window title.
        let output = format!("a{c}31mb{c}c\x1b]0;t{c}d\x07e");
        let mut terminal = Terminal::new(40, 2, 0);
        terminal.feed(output.as_bytes());
        let log = made(&dir, &key, 1, output.as_bytes());
        let to = dir.0.join(format!("{code}.txt"));
        export(&log, &key, &to).expect("export");
        assert_eq!(text(&to), terminal.row_text(0), "U+{code:04X}");
    }
}
