//! Removing logs that are older than the retention period.

use std::fs::{self, OpenOptions, TryLockError};
use std::io;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use crate::{Error, LogKey, list, lock_path};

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
    let listing = list(directory, key)?;
    let mut pruned = Pruned {
        unreadable: listing.unreadable,
        ..Pruned::default()
    };
    let keep = u64::from(days.get()) * 86_400;
    for log in listing.logs {
        // A time in the future counts as new.
        if now.saturating_sub(log.last) <= keep {
            continue;
        }
        if running(&log.path) {
            pruned.running.push(log.path);
        } else if fs::remove_file(&log.path).is_ok() {
            let _ = fs::remove_file(lock_path(&log.path));
            pruned.removed.push(log.path);
        } else {
            pruned.failed.push(log.path);
        }
    }
    Ok(pruned)
}

/// Whether a writer holds the lock of this log.
fn running(log: &Path) -> bool {
    match OpenOptions::new().write(true).open(lock_path(log)) {
        Err(error) => error.kind() != io::ErrorKind::NotFound,
        // A lock left by a crash can be taken; so can it not on file systems
        // without locking, and then the log stays.
        Ok(file) => !matches!(file.try_lock(), Ok::<(), TryLockError>(())),
    }
}
