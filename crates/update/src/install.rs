//! Putting a verified update in place, keeping the old files.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use crate::{Error, Update, sha256};

/// What was replaced. The old files stay next to the new ones as `NAME.old`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Installed {
    pub replaced: Vec<String>,
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Write `bytes` to a new file and have it on the disk before it is used.
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    remove(path)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o755);
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Keep a copy of `target` as `old`. Under a temporary name first, so that an
/// earlier `old` stays whole until the new one is.
fn keep(target: &Path, old: &Path) -> io::Result<()> {
    let temporary = with_suffix(old, ".tmp");
    write_new(&temporary, &std::fs::read(target)?)?;
    std::fs::rename(&temporary, old).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

/// Move `new` over `target`, keeping the old content as `old`.
fn swap(new: &Path, target: &Path, old: &Path) -> io::Result<()> {
    if !target.exists() {
        return std::fs::rename(new, target);
    }
    if cfg!(windows) {
        // Windows will not overwrite a running program, but it will rename it.
        remove(old)?;
        std::fs::rename(target, old)?;
        std::fs::rename(new, target)
    } else {
        // Here the rename replaces in one step: there is no moment without the
        // program. A copy, because USB sticks often have no hard links.
        keep(target, old)?;
        std::fs::rename(new, target)
    }
}

/// Undo a swap: put the file that was there back, or remove one that was not.
fn restore(target: &Path, old: &Path, was_there: bool) -> io::Result<()> {
    if was_there {
        std::fs::rename(old, target)
    } else {
        remove(target)
    }
}

impl Update {
    /// Replace the files in `dir`, the folder of the running program. Either
    /// all are replaced or the old ones are put back. Takes effect at the next
    /// start.
    pub fn install(&self, dir: &Path) -> Result<Installed, Error> {
        self.install_with(dir, swap)
    }

    fn install_with(
        &self,
        dir: &Path,
        swap: impl Fn(&Path, &Path, &Path) -> io::Result<()>,
    ) -> Result<Installed, Error> {
        let failed = |e: io::Error| Error::File(e.kind());
        // Only into a folder that holds this program.
        if !dir.join(self.platform.program()).is_file() {
            return Err(Error::File(io::ErrorKind::NotFound));
        }
        // The program last: its libraries are there when it is.
        let mut files: Vec<_> = self.files.iter().collect();
        files.sort_by_key(|(name, _)| name == self.platform.program());
        files.retain(|(name, bytes)| {
            std::fs::read(dir.join(name)).map_or(true, |now| sha256(&now) != sha256(bytes))
        });
        // Everything is written before anything is replaced.
        let new = |name: &str| with_suffix(&dir.join(name), ".new");
        let staged = files
            .iter()
            .try_for_each(|(name, bytes)| write_new(&new(name), bytes));
        let mut installed = Installed::default();
        // Whether each file that was tried had an earlier one.
        let mut tried = Vec::new();
        let result = staged.and_then(|()| {
            files.iter().try_for_each(|(name, _)| {
                let target = dir.join(name);
                let old = with_suffix(&target, ".old");
                // An old copy of an earlier update must not be taken for the
                // previous version of this file.
                if !target.exists() {
                    remove(&old)?;
                }
                tried.push((name, target.exists()));
                swap(&new(name), &target, &old)?;
                installed.replaced.push(name.clone());
                Ok(())
            })
        });
        for (name, _) in &files {
            let _ = std::fs::remove_file(new(name));
        }
        if let Err(error) = result {
            let lost: Vec<String> = tried
                .into_iter()
                .filter(|(name, was_there)| {
                    let target = dir.join(name);
                    // The one that failed is only put back when it is gone.
                    let changed = installed.replaced.contains(name) || !target.exists();
                    changed && restore(&target, &with_suffix(&target, ".old"), *was_there).is_err()
                })
                .map(|(name, _)| name.clone())
                .collect();
            return Err(if lost.is_empty() {
                failed(error)
            } else {
                Error::NotRestored(lost)
            });
        }
        // Make the renames last through a power cut where that is possible.
        if let Ok(dir) = std::fs::File::open(dir) {
            let _ = dir.sync_all();
        }
        Ok(installed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Platform, Version};

    struct Dir(PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dir(name: &str, files: &[(&str, &str)]) -> Dir {
        let dir = std::env::temp_dir().join(format!("update-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, content) in files {
            std::fs::write(dir.join(name), content).unwrap();
        }
        Dir(dir)
    }

    fn windows() -> Update {
        Update {
            version: Version(2, 0, 0),
            platform: Platform::WindowsX86_64,
            // The program first here; it must still be installed last.
            files: vec![
                ("ssh-manager.exe".into(), b"new program".to_vec()),
                ("aws_lc_fips_2.dll".into(), b"new library".to_vec()),
            ],
        }
    }

    fn read(dir: &Dir, name: &str) -> Option<String> {
        std::fs::read_to_string(dir.0.join(name)).ok()
    }

    fn count(dir: &Dir) -> usize {
        std::fs::read_dir(&dir.0).unwrap().count()
    }

    #[test]
    fn replaces_and_keeps_the_old_one() {
        let dir = dir("replace", &[("ssh-manager.exe", "old program")]);
        let installed = windows().install(&dir.0).unwrap();
        assert_eq!(installed.replaced, ["aws_lc_fips_2.dll", "ssh-manager.exe"]);
        assert_eq!(read(&dir, "ssh-manager.exe").unwrap(), "new program");
        assert_eq!(read(&dir, "ssh-manager.exe.old").unwrap(), "old program");
        assert_eq!(read(&dir, "aws_lc_fips_2.dll").unwrap(), "new library");
        assert_eq!(count(&dir), 3);
        // Again: nothing differs, so nothing is touched and .old stays.
        assert_eq!(windows().install(&dir.0).unwrap(), Installed::default());
        assert_eq!(read(&dir, "ssh-manager.exe.old").unwrap(), "old program");
    }

    #[test]
    fn a_failure_halfway_puts_everything_back() {
        let dir = dir(
            "halfway",
            &[
                ("ssh-manager.exe", "old program"),
                ("aws_lc_fips_2.dll", "old library"),
            ],
        );
        let error = windows().install_with(&dir.0, |new, target, old| {
            if target.ends_with("ssh-manager.exe") {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            swap(new, target, old)
        });
        assert_eq!(error, Err(Error::File(io::ErrorKind::PermissionDenied)));
        assert_eq!(read(&dir, "ssh-manager.exe").unwrap(), "old program");
        assert_eq!(read(&dir, "aws_lc_fips_2.dll").unwrap(), "old library");
        assert!(read(&dir, "ssh-manager.exe.new").is_none());
        assert!(read(&dir, "aws_lc_fips_2.dll.new").is_none());
    }

    #[test]
    fn a_file_moved_away_by_a_failed_swap_is_put_back() {
        let dir = dir("moved", &[("ssh-manager.exe", "old program")]);
        let error = windows().install_with(&dir.0, |new, target, old| {
            if target.ends_with("ssh-manager.exe") {
                std::fs::rename(target, old)?;
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            swap(new, target, old)
        });
        assert_eq!(error, Err(Error::File(io::ErrorKind::PermissionDenied)));
        assert_eq!(read(&dir, "ssh-manager.exe").unwrap(), "old program");
        assert!(read(&dir, "aws_lc_fips_2.dll").is_none());
    }

    #[test]
    fn a_failed_restore_is_reported() {
        let dir = dir(
            "lost",
            &[
                ("ssh-manager.exe", "old program"),
                ("aws_lc_fips_2.dll", "old library"),
            ],
        );
        let error = windows().install_with(&dir.0, |new, target, old| {
            if target.ends_with("ssh-manager.exe") {
                std::fs::remove_file(target.with_file_name("aws_lc_fips_2.dll.old"))?;
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            swap(new, target, old)
        });
        let lost = vec!["aws_lc_fips_2.dll".to_owned()];
        assert_eq!(error, Err(Error::NotRestored(lost)));
        // Not removed: there is nothing to put in its place.
        assert_eq!(read(&dir, "aws_lc_fips_2.dll").unwrap(), "new library");
    }

    #[cfg(not(windows))]
    #[test]
    fn the_earlier_old_file_stays_until_the_new_copy_is_whole() {
        let dir = dir(
            "whole",
            &[("ssh-manager.exe", "old"), ("ssh-manager.exe.old", "older")],
        );
        // The temporary name cannot be written.
        let blocked = dir.0.join("ssh-manager.exe.old.tmp");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("kept"), "x").unwrap();
        assert!(windows().install(&dir.0).is_err());
        assert_eq!(read(&dir, "ssh-manager.exe.old").unwrap(), "older");
        assert_eq!(read(&dir, "ssh-manager.exe").unwrap(), "old");
    }

    #[test]
    fn only_next_to_the_program() {
        let dir = dir("empty", &[]);
        let error = windows().install(&dir.0);
        assert_eq!(error, Err(Error::File(io::ErrorKind::NotFound)));
        assert_eq!(count(&dir), 0);
    }
}
