//! Paths on the server.

use crate::Error;

/// The path of `name` inside `directory` on the server. The name must be a
/// single file name: it can never point outside the directory.
pub fn remote_path(directory: &[u8], name: &[u8]) -> Result<Vec<u8>, Error> {
    if !is_name(name) {
        return Err(Error::UnsafeName);
    }
    let mut path = directory.to_vec();
    if !path.is_empty() && !path.ends_with(b"/") {
        path.push(b'/');
    }
    path.extend_from_slice(name);
    Ok(path)
}

fn is_name(name: &[u8]) -> bool {
    !matches!(name, b"" | b"." | b"..") && !name.contains(&b'/') && !name.contains(&0)
}

/// Split a path into its directory, ending in a slash unless empty, and name.
///
/// A path ending in a slash is refused: servers follow a link written that way.
pub(crate) fn split(path: &[u8]) -> Result<(&[u8], &[u8]), Error> {
    let at = path.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1);
    let (directory, name) = path.split_at(at);
    if !is_name(name) || directory.contains(&0) {
        return Err(Error::UnsafeName);
    }
    Ok((directory, name))
}

#[cfg(test)]
mod tests {
    use super::{remote_path, split};

    #[test]
    fn a_new_name_stays_in_its_directory() {
        for bad in ["", ".", "..", "a/b", "../x", "/x", "a\0"] {
            assert!(remote_path(b"/d", bad.as_bytes()).is_err(), "{bad:?}");
        }
        assert_eq!(remote_path(b"/d", b"x").expect("name"), b"/d/x");
        assert_eq!(remote_path(b"/", b"x").expect("name"), b"/x");
        assert_eq!(remote_path(b"", b"x").expect("name"), b"x");
    }

    #[test]
    fn paths_that_mean_more_than_one_thing_are_refused() {
        for bad in ["", "/", "a/", "link/", "/d/.", "/d/..", "..", "a\0/b"] {
            assert!(split(bad.as_bytes()).is_err(), "{bad:?}");
        }
        let (directory, name) = split(b"/d/e/f").expect("path");
        assert_eq!((directory, name), (&b"/d/e/"[..], &b"f"[..]));
        assert_eq!(split(b"f").expect("path").0, b"");
    }
}
