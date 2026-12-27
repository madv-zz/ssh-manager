//! Where a release comes from: the download site or a folder.

use std::io::Read;
use std::path::PathBuf;

use crate::http::{self, Url};
use crate::{Error, Version};

/// The names of the signed list and its signature.
pub const MANIFEST: &str = "update.txt";
pub const SIGNATURE: &str = "update.txt.sig";

/// Gives the files of one release. What it gives is not trusted.
pub trait Source {
    /// The file `name` of release `version` (`None`: the newest), at most
    /// `limit` bytes.
    fn get(&self, version: Option<Version>, name: &str, limit: usize) -> Result<Vec<u8>, Error>;
}

/// A folder with the files of a release, for a computer without internet.
pub struct Folder(pub PathBuf);

impl Source for Folder {
    fn get(&self, _: Option<Version>, name: &str, limit: usize) -> Result<Vec<u8>, Error> {
        let failed = |e: std::io::Error| Error::File(e.kind());
        let path = self.0.join(name);
        // A pipe or device would block or never end.
        if !std::fs::metadata(&path).map_err(failed)?.is_file() {
            return Err(Error::File(std::io::ErrorKind::InvalidInput));
        }
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(failed)?
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(failed)?;
        if bytes.len() > limit {
            return Err(Error::TooLarge);
        }
        Ok(bytes)
    }
}

/// The releases of this project, over HTTPS. Only to be used after a click.
pub struct Https {
    releases: Url,
}

impl Https {
    /// The releases page of this project. Opens nothing.
    pub fn official() -> Result<Self, Error> {
        let releases = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");
        Url::parse(releases)
            .map(|releases| Https { releases })
            .ok_or(Error::Protocol)
    }

    fn address(&self, version: Option<Version>, name: &str) -> Url {
        match version {
            None => self.releases.join(&format!("latest/download/{name}")),
            // The files of the version that was offered, also when a newer one
            // is published meanwhile.
            Some(v) => self.releases.join(&format!("download/v{v}/{name}")),
        }
    }
}

impl Source for Https {
    fn get(&self, version: Option<Version>, name: &str, limit: usize) -> Result<Vec<u8>, Error> {
        http::get(self.address(version, name), limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_addresses() {
        let https = Https::official().unwrap();
        let base = "https://github.com/madv-zz/ssh-manager/releases";
        assert_eq!(
            https.address(None, MANIFEST).to_string(),
            format!("{base}/latest/download/update.txt")
        );
        assert_eq!(
            https.address(Some(Version(1, 2, 3)), "a").to_string(),
            format!("{base}/download/v1.2.3/a")
        );
    }

    #[test]
    fn folder_stops_at_the_limit() {
        let dir = std::env::temp_dir().join(format!("update-folder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("five"), b"12345").unwrap();
        let folder = Folder(dir.clone());
        assert_eq!(folder.get(None, "five", 5).unwrap(), b"12345");
        assert_eq!(folder.get(None, "five", 4), Err(Error::TooLarge));
        assert!(matches!(folder.get(None, "none", 4), Err(Error::File(_))));
        assert!(matches!(folder.get(None, ".", 4), Err(Error::File(_))));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
