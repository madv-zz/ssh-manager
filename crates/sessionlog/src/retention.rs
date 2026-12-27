//! Removing logs that are older than the retention period.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use crate::{Error, Listing, LogKey, list, lock_path, summary};

/// Days a log is kept unless the user chose otherwise.
pub const DEFAULT_DAYS: NonZeroU32 = NonZeroU32::new(90).expect("not zero");

#[derive(Debug, Default)]
pub struct Pruned {
    pub removed: Vec<PathBuf>,
    /// Old enough, but still being written (or that cannot be ruled out).
    pub running: Vec<PathBuf>,
    /// Named like a log but not readable with this key, so kept.
    pub unreadable: Vec<PathBuf>,
    /// Old enough, but could not be removed.
    pub failed: Vec<PathBuf>,
}

/// Remove the logs in `directory` whose last record is more than `days` old.
///
/// Only files that open with the log key are removed: whatever else is in the
/// directory stays, also logs made with another key.
pub fn prune(directory: &Path, key: &LogKey, now: u64, days: NonZeroU32) -> Result<Pruned, Error> {
    Ok(sweep(list(directory, key)?, key, now, days))
}

/// The ages in `listing` only pick the candidates: a writer may have added to
/// a log and finished since it was read.
fn sweep(listing: Listing, key: &LogKey, now: u64, days: NonZeroU32) -> Pruned {
    let mut pruned = Pruned {
        unreadable: listing.unreadable,
        ..Pruned::default()
    };
    let keep = u64::from(days.get()) * 86_400;
    // A time in the future counts as new.
    let old = |last: u64| now.saturating_sub(last) > keep;
    for log in listing.logs {
        if !old(log.last) {
            continue;
        }
        // Held until the log is gone.
        let Ok(_lock) = claim(&log.path) else {
            pruned.running.push(log.path);
            continue;
        };
        // No writer can add to it from here on: look again.
        match summary(&log.path, key) {
            Ok(now_there) if old(now_there.last) => {}
            Ok(_) => continue,
            Err(_) => {
                pruned.failed.push(log.path);
                continue;
            }
        }
        if fs::remove_file(&log.path).is_ok() {
            let _ = fs::remove_file(lock_path(&log.path));
            pruned.removed.push(log.path);
        } else {
            pruned.failed.push(log.path);
        }
    }
    pruned
}

/// Take the lock of this log. An error means a writer holds it, or that this
/// cannot be ruled out; `None` that there is no lock file: its writer is done.
fn claim(log: &Path) -> Result<Option<File>, ()> {
    match OpenOptions::new().write(true).open(lock_path(log)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
        // A lock left by a crash can be taken. On file systems without
        // locking it cannot, and then the log stays.
        Ok(file) => file.try_lock().map(|()| Some(file)).map_err(|_| ()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Writer;

    #[test]
    fn a_log_that_got_younger_after_it_was_listed_stays() {
        let directory =
            std::env::temp_dir().join(format!("sessionlog-race-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let key = LogKey::generate().expect("key");
        let now = 1000 * 86_400;
        let mut writer = Writer::create(&directory, &key, "h", 1).expect("create");
        let path = writer.path().to_owned();
        let listing = list(&directory, &key).expect("list");
        writer.write(now, b"new output").expect("write");
        writer.finish(now).expect("finish");

        let pruned = sweep(listing, &key, now, DEFAULT_DAYS);
        assert!(pruned.removed.is_empty() && path.exists());
        let _ = fs::remove_dir_all(&directory);
    }
}
