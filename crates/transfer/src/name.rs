//! Names that come from a server.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::Error;

/// Text with everything replaced that could mislead on screen: control
/// characters and the marks that change the order or visibility of letters.
pub fn printable(text: &str) -> String {
    text.chars()
        .map(|c| if misleading(c) { '\u{fffd}' } else { c })
        .collect()
}

fn misleading(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// Where a file with this server-given name goes inside `directory`.
///
/// The name must be a single, ordinary file name: it can never point outside
/// the directory.
pub fn destination_in(directory: &Path, name: &[u8]) -> Result<PathBuf, Error> {
    let name = local_name(name, cfg!(windows)).ok_or(Error::UnsafeName)?;
    Ok(directory.join(name))
}

fn local_name(name: &[u8], windows: bool) -> Option<OsString> {
    if matches!(name, b"" | b"." | b"..") || name.contains(&b'/') {
        return None;
    }
    if String::from_utf8_lossy(name).chars().any(misleading) {
        return None;
    }
    if windows && !fits_windows(std::str::from_utf8(name).ok()?) {
        return None;
    }
    from_bytes(name)
}

/// Windows gives some characters and names a meaning of their own: a drive, a
/// stream inside a file or a device.
fn fits_windows(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_uppercase();
    let numbered = |prefix| {
        stem.strip_prefix(prefix).is_some_and(|rest: &str| {
            rest.chars().count() == 1 && rest.chars().all(|c| c.is_numeric())
        })
    };
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || numbered("COM")
        || numbered("LPT");
    !(device
        || name.ends_with(['.', ' '])
        || name.contains(['\\', ':', '<', '>', '"', '|', '?', '*']))
}

#[cfg(unix)]
#[expect(clippy::unnecessary_wraps, reason = "can fail on other systems")]
fn from_bytes(name: &[u8]) -> Option<OsString> {
    use std::os::unix::ffi::OsStringExt;
    Some(OsString::from_vec(name.to_vec()))
}

#[cfg(not(unix))]
fn from_bytes(name: &[u8]) -> Option<OsString> {
    String::from_utf8(name.to_vec()).ok().map(OsString::from)
}

#[cfg(test)]
mod tests {
    use super::{local_name, printable};

    #[test]
    fn names_that_leave_the_directory_are_refused() {
        for bad in ["", ".", "..", "/", "../x", "a/b", "/etc/passwd", "a\0b"] {
            assert!(local_name(bad.as_bytes(), false).is_none(), "{bad:?}");
            assert!(local_name(bad.as_bytes(), true).is_none(), "{bad:?}");
        }
        for fine in ["a", ".profile", "...", "a b.txt"] {
            assert!(local_name(fine.as_bytes(), false).is_some(), "{fine:?}");
        }
    }

    #[test]
    fn misleading_characters_are_refused_and_not_shown() {
        for bad in ["a\nb", "a\u{1b}[2J", "gpj\u{202e}exe", "a\u{200b}"] {
            assert!(local_name(bad.as_bytes(), false).is_none(), "{bad:?}");
            assert!(printable(bad).contains('\u{fffd}'), "{bad:?}");
            assert!(!printable(bad).contains(['\n', '\u{1b}', '\u{202e}', '\u{200b}']));
        }
    }

    #[test]
    fn windows_has_more_names_that_mean_something_else() {
        for bad in [
            r"..\x",
            r"a\b",
            "c:x",
            "file:stream",
            "CON",
            "nul.txt",
            "Com1",
            "LPT9.log",
            "COM¹",
            "aux .c",
            "a.",
            "a ",
            "a?b",
            "a*",
            "a|b",
        ] {
            assert!(local_name(bad.as_bytes(), true).is_none(), "{bad:?}");
        }
        for fine in ["console", "com10", "nullable.rs", ".gitignore"] {
            assert!(local_name(fine.as_bytes(), true).is_some(), "{fine:?}");
        }
        assert!(local_name(b"c:x", false).is_some());
        assert!(local_name(b"\xff", true).is_none());
    }
}
