//! What the `PuTTY` of this user has stored: on Windows in the registry, which
//! is only read, elsewhere in `~/.putty` or `~/.config/putty`.
//!
//! The content is as untrusted as a file from someone else.

#[cfg(not(windows))]
use std::path::Path;

use crate::imported::{Failure, Found};
use crate::resolve::Environment;

/// The stored sessions.
#[cfg(not(windows))]
pub fn read(environment: &Environment) -> Result<Found, Failure> {
    let directory = |name: &str| environment.home.join(name);
    let root = [directory(".putty"), directory(".config/putty")]
        .into_iter()
        .find(|path| path.is_dir())
        .ok_or(Failure::NoPutty)?;
    read_directory(&root)
}

#[cfg(not(windows))]
fn read_directory(root: &Path) -> Result<Found, Failure> {
    let sessions = root.join("sessions");
    if sessions.is_dir() {
        crate::imported::read(&sessions)
    } else {
        Ok(Found::default())
    }
}

#[cfg(windows)]
pub use registry::read;

/// `windows-registry` wraps the Windows calls; no `unsafe` of our own.
#[cfg(windows)]
mod registry {
    use import::{MAX_SESSIONS, putty};
    use windows_registry::{CURRENT_USER, Key, Type, Value};

    use super::{Environment, Failure, Found};

    const SESSIONS: &str = r"Software\SimonTatham\PuTTY\Sessions";
    /// Values of one registry key: `PuTTY` writes some two hundred.
    const MAX_VALUES: usize = MAX_SESSIONS;
    /// Bytes of one value.
    const MAX_VALUE: usize = 32 * 1024;
    const MAX_TOTAL: usize = 32 * 1024 * 1024;

    pub fn read(_: &Environment) -> Result<Found, Failure> {
        let sessions = CURRENT_USER.open(SESSIONS).map_err(|_| Failure::NoPutty)?;
        let mut total = 0;
        let mut stored = Vec::new();
        for name in sessions.keys().map_err(|_| Failure::Unreadable)? {
            if stored.len() > MAX_SESSIONS {
                return Err(Failure::TooMany);
            }
            let Ok(key) = sessions.open(&name) else {
                continue;
            };
            stored.push((name, values(&key, &mut total)?));
        }
        let mut found = Found::default();
        found.take(putty::stored(stored).map_err(|_| Failure::TooMany)?)?;
        Ok(found)
    }

    /// Text and numbers; other kinds are not used.
    fn values(key: &Key, total: &mut usize) -> Result<Vec<(String, String)>, Failure> {
        let mut out = Vec::new();
        let listed = key.values().map_err(|_| Failure::Unreadable)?;
        for (count, (name, value)) in listed.enumerate() {
            if count >= MAX_VALUES {
                return Err(Failure::TooMany);
            }
            *total += name.len() + value.len();
            if *total > MAX_TOTAL {
                return Err(Failure::TooMany);
            }
            if value.len() <= MAX_VALUE
                && let Some(text) = text(value)
            {
                out.push((name, text));
            }
        }
        Ok(out)
    }

    fn text(value: Value) -> Option<String> {
        match value.ty() {
            Type::String => String::try_from(value).ok(),
            Type::U32 => u32::try_from(value).ok().map(|n| n.to_string()),
            _ => None,
        }
    }
}
