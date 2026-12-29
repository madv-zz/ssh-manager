//! A list in a file, typically on a network share. Locks are not reliable
//! there, so the file is also compared just before it is replaced, and the
//! previous version is kept.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::format::{Access, Host, List, MAX_BYTES};
use crate::{Error, Source};

/// The list in a directory.
pub const LIST_NAME: &str = "hosts.toml";

/// One change to publish, with what the user saw when making it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Edit {
    /// The host in the source as the user knew it; `None` to add one.
    pub before: Option<Host>,
    /// What it has to become; `None` to remove it.
    pub after: Option<Host>,
}

impl Edit {
    pub fn id(&self) -> &str {
        let host = self.after.as_ref().or(self.before.as_ref());
        host.map_or("", |host| &host.id)
    }
}

/// An edit that someone else got to first. To keep yours, publish it again
/// with `before` set to `theirs`; to keep theirs, drop the edit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Conflict {
    pub edit: Edit,
    /// What the file has now.
    pub theirs: Option<Host>,
}

#[derive(Clone, Debug)]
pub struct FileSource {
    path: PathBuf,
}

impl Source for FileSource {
    fn fetch(&self) -> Result<List, Error> {
        List::from_toml(&read(&self.path)?)
    }
}

impl FileSource {
    /// A list file, or a directory holding [`LIST_NAME`].
    pub fn new(path: &Path) -> Self {
        let path = if path.is_dir() {
            path.join(LIST_NAME)
        } else {
            path.to_owned()
        };
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Start a new list. Never replaces anything.
    pub fn create(&self, list: &List) -> Result<(), Error> {
        let bytes = list.to_toml()?.into_bytes();
        let _lock = lock(&self.path)?;
        if fs::symlink_metadata(&self.path).is_ok() {
            return Err(Error::Exists);
        }
        let new = Temporary::write(&self.path, &bytes, None)?;
        new.rename(&self.path)?;
        Ok(())
    }

    /// Apply the edits to the list as it is now, all or none, and return the
    /// result. `user` is only checked by this program, see [`Access`].
    pub fn publish(&self, user: &str, edits: &[Edit]) -> Result<List, Error> {
        self.rewrite(user, |list| apply(list, user, edits))
    }

    /// Change who may publish; only those who may now can do this.
    pub fn set_access(&self, user: &str, access: Access) -> Result<List, Error> {
        self.rewrite(user, |list| {
            List::new(access, list.hosts().cloned().collect())
        })
    }

    fn rewrite(
        &self,
        user: &str,
        change: impl FnOnce(&List) -> Result<List, Error>,
    ) -> Result<List, Error> {
        // Everything that opens the list comes after the lock: Windows refuses
        // to open a file that another writer is just replacing.
        let _lock = lock(&self.path)?;
        // Replacing a link would leave its target behind, unchanged.
        if !fs::symlink_metadata(&self.path)?.is_file() {
            return Err(Error::Invalid {
                host: None,
                field: "a link or other special file as list",
            });
        }
        // The rename below only needs a writable directory. Someone who may not
        // write the file itself must not replace it either.
        OpenOptions::new().append(true).open(&self.path)?;
        let old = read(&self.path)?;
        let list = List::from_toml(&old)?;
        if !list.access().allows(user) {
            return Err(Error::NotAllowed);
        }
        let new = change(&list)?;
        if new != list {
            replace(&self.path, &old, new.to_toml()?.as_bytes(), || {})?;
        }
        Ok(new)
    }
}

/// The list with the edits applied, all or none.
pub(crate) fn apply(list: &List, user: &str, edits: &[Edit]) -> Result<List, Error> {
    if !list.access().allows(user) {
        return Err(Error::NotAllowed);
    }
    let mut hosts: Vec<Host> = list.hosts().cloned().collect();
    let mut conflicts = Vec::new();
    for edit in edits {
        let id = edit.id();
        if edit.before.as_ref().is_some_and(|before| before.id != id) {
            return Err(Error::Invalid {
                host: None,
                field: "edit",
            });
        }
        let at = hosts.iter().position(|host| host.id == id);
        let theirs = at.map(|at| &hosts[at]);
        if theirs == edit.after.as_ref() {
            continue;
        }
        if theirs != edit.before.as_ref() {
            conflicts.push(Conflict {
                edit: edit.clone(),
                theirs: theirs.cloned(),
            });
            continue;
        }
        match (at, &edit.after) {
            (Some(at), Some(host)) => hosts[at] = host.clone(),
            (Some(at), None) => {
                hosts.remove(at);
            }
            (None, Some(host)) => hosts.push(host.clone()),
            (None, None) => {}
        }
    }
    if !conflicts.is_empty() {
        return Err(Error::Conflicts(conflicts));
    }
    List::new(list.access().clone(), hosts)
}

/// Replace `path`, which must still hold `old`, and keep that as `.previous`.
/// `last` runs just before the comparison, for the test of exactly that.
fn replace(path: &Path, old: &[u8], new: &[u8], last: impl FnOnce()) -> Result<(), Error> {
    let permissions = fs::metadata(path)?.permissions();
    let next = Temporary::write(path, new, Some(permissions.clone()))?;
    let previous = Temporary::write(path, old, Some(permissions))?;
    last();
    if read(path)? != old {
        return Err(Error::Changed);
    }
    previous.rename(&beside(path, ".previous"))?;
    next.rename(path)?;
    Ok(())
}

/// A file beside the list, removed again unless it was renamed into place.
struct Temporary(Option<PathBuf>);

impl Temporary {
    fn write(path: &Path, bytes: &[u8], permissions: Option<fs::Permissions>) -> io::Result<Self> {
        // Unique, so that two writers without a working lock never share one.
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let name = beside(
            path,
            &format!(
                ".new-{}-{}-{time}",
                std::process::id(),
                COUNT.fetch_add(1, Ordering::Relaxed)
            ),
        );
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&name)?;
        let temporary = Self(Some(name));
        file.write_all(bytes)?;
        // Others must be able to read it as before.
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        Ok(temporary)
    }

    fn rename(mut self, to: &Path) -> io::Result<()> {
        if let Some(from) = &self.0 {
            rename(from, to)?;
            self.0 = None;
            sync_directory(to);
        }
        Ok(())
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

/// On Windows a virus scanner or a reader may hold the file for a moment, and
/// replacing it is refused meanwhile.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = if cfg!(windows) { 20 } else { 0 };
    loop {
        match fs::rename(from, to) {
            Err(error) if tries > 0 && error.kind() == io::ErrorKind::PermissionDenied => {
                tries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            result => return result,
        }
    }
}

/// `path` with something added to the file name.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn lock(path: &Path) -> Result<File, Error> {
    let name = beside(path, ".lock");
    // Never follow a planted link, and do not hang on a planted pipe.
    if fs::symlink_metadata(&name).is_ok_and(|found| !found.is_file()) {
        return Err(Error::Invalid {
            host: None,
            field: "the lock file",
        });
    }
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(name)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::InUse),
        // Some shares cannot lock; the comparison before writing remains.
        Err(TryLockError::Error(error)) if error.kind() == io::ErrorKind::Unsupported => Ok(file),
        Err(TryLockError::Error(error)) => Err(Error::Io(error)),
    }
}

/// At most [`MAX_BYTES`], and only from a real file: opening a pipe would hang.
fn read(path: &Path) -> Result<Vec<u8>, Error> {
    if !fs::metadata(path)?.is_file() {
        return Err(Error::Syntax(None));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    Ok(bytes)
}

/// The rename itself has to reach the disk too. The file is in place already,
/// so a file system that cannot do this is not a failed save.
fn sync_directory(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        if let Ok(directory) = File::open(parent) {
            let _ = directory.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_just_before_writing_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("sync-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        let path = dir.join(LIST_NAME);
        fs::write(&path, "old").expect("write");

        let result = replace(&path, b"old", b"mine", || {
            fs::write(&path, "theirs").expect("write");
        });
        assert!(matches!(result, Err(Error::Changed)), "{result:?}");
        assert_eq!(fs::read(&path).expect("read"), b"theirs");
        assert_eq!(fs::read_dir(&dir).expect("dir").count(), 1, "no left-overs");
        let _ = fs::remove_dir_all(&dir);
    }
}
