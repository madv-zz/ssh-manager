//! The `text/uri-list` that a file manager hands over (RFC 2483).

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

/// The local files in the list. Anything else is left out: comments, other
/// schemes, files on another machine and broken escapes.
pub fn paths(list: &[u8]) -> Vec<PathBuf> {
    list.split(|&byte| byte == b'\n')
        .filter_map(|line| path(line.strip_suffix(b"\r").unwrap_or(line)))
        .collect()
}

fn path(line: &[u8]) -> Option<PathBuf> {
    let rest = line.strip_prefix(b"file://")?;
    // Only this machine: an empty name or localhost before the path.
    let rest = rest.strip_prefix(b"localhost").unwrap_or(rest);
    if !rest.starts_with(b"/") {
        return None;
    }
    let mut bytes = Vec::with_capacity(rest.len());
    let mut rest = rest.iter().copied();
    while let Some(byte) = rest.next() {
        let byte = if byte == b'%' {
            let high = char::from(rest.next()?).to_digit(16)?;
            let low = char::from(rest.next()?).to_digit(16)?;
            u8::try_from(high * 16 + low).ok()?
        } else {
            byte
        };
        if byte == 0 {
            return None;
        }
        bytes.push(byte);
    }
    Some(PathBuf::from(OsString::from_vec(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_files_are_decoded() {
        let list = b"# from a file manager\r\nfile:///tmp/a%20b%C3%A9.txt\r\nfile://localhost/etc/motd\r\n";
        assert_eq!(
            paths(list),
            [
                PathBuf::from("/tmp/a b\u{e9}.txt"),
                PathBuf::from("/etc/motd")
            ]
        );
    }

    #[test]
    fn everything_else_is_left_out() {
        for line in [
            "https://example.org/x",
            "file://otherhost/etc/passwd",
            "file:relative",
            "file:///a%00b",
            "file:///a%2",
            "file:///a%zz",
            "",
        ] {
            assert!(paths(line.as_bytes()).is_empty(), "{line}");
        }
    }
}
