//! Destroying everything the program owns ("Wipe all", `--destroy`).
//!
//! First the key material: every copy of the vault is overwritten, so that
//! what is left encrypted cannot be read from them. Then the files are
//! overwritten and removed, and the program itself last. Only files that are
//! recognised as the program's own are touched: files in the data directory
//! with one of the fixed names *and* the matching content, and backups and key
//! files that the vault says the program made and that still hold what was
//! made.
//! Links and junctions are never followed, and a directory is only removed
//! when it is empty.
//!
//! Overwriting is a single pass of zeros. On flash memory (SSD, USB drive) and
//! on file systems that write elsewhere, old copies can survive it.

use std::fs::{self, File, Metadata, OpenOptions, TryLockError};
use std::io::{self, BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use sessionlog::EXPORT_HEADER;
use vault::format::MAGIC;
use zeroize::Zeroizing;

use crate::lang::{Texts, fill};
use crate::resolve::names;
use crate::storage::Data;
use crate::updates::{LOCK as UPDATE_LOCK, SEEN, SEEN_KEY, SEEN_NEW};

const LOGS: &str = "logs";
const LOCK: &str = "vault.lock";
const LOG_MAGIC: &[u8] = b"SSHMLOG\0";
/// A backup is a vault, which is never larger.
const MAX_OUTSIDE: u64 = 64 * 1024 * 1024;

/// Where the program keeps things.
#[derive(Clone, Debug, Default)]
pub struct Places {
    pub data: PathBuf,
    /// The program file to remove; `None` leaves it (tests).
    pub program: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Vault,
    Lock,
    Appearance,
    UpdateSeen,
    UpdateLock,
    AuditExport,
    LogExport,
    SessionLog,
    /// In a temporary directory of git that was left behind.
    GitScratch,
}

/// What is in the data directory.
#[derive(Debug, Default)]
pub struct Listing {
    pub own: Vec<(PathBuf, Kind)>,
    /// Not made by the program; never touched.
    pub unknown: Vec<PathBuf>,
    /// A name of the program with other content: damaged, or someone else's.
    /// Not touched either.
    pub damaged: Vec<(PathBuf, Why)>,
    /// The data or log directory is a link or cannot be read: nothing in it is
    /// touched.
    pub blocked: Vec<(PathBuf, Why)>,
    /// Temporary directories of git, the deepest first; removed once empty.
    pub directories: Vec<PathBuf>,
}

/// Why something was not destroyed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Why {
    /// A link or junction; what it points to is left alone.
    Link,
    NotAFile,
    /// The file has a second name (hard link), so it may be someone else's.
    Shared,
    /// Removed, or still there, without having been overwritten.
    Overwrite(io::ErrorKind),
    Remove(io::ErrorKind),
    Read(io::ErrorKind),
    /// Has a name of the program, but not its content.
    Unrecognised,
    /// Recorded, but not there (or on a drive that is not connected).
    Missing,
    /// Recorded, but it holds something else now.
    Changed,
    /// Replaced while being destroyed.
    Swapped,
}

impl Why {
    pub fn describe(self, texts: &Texts) -> String {
        let with = |text: &str, kind: io::ErrorKind| fill(text, &[&kind.to_string()]);
        match self {
            Self::Link => texts.wipe_why_link.to_owned(),
            Self::NotAFile => texts.wipe_why_not_file.to_owned(),
            Self::Shared => texts.wipe_why_shared.to_owned(),
            Self::Overwrite(kind) => with(texts.wipe_why_overwrite, kind),
            Self::Remove(kind) => with(texts.wipe_why_remove, kind),
            Self::Read(kind) => with(texts.wipe_why_read, kind),
            Self::Unrecognised => texts.wipe_why_unrecognised.to_owned(),
            Self::Missing => texts.wipe_why_missing.to_owned(),
            Self::Changed => texts.wipe_why_changed.to_owned(),
            Self::Swapped => texts.wipe_why_swapped.to_owned(),
        }
    }
}

fn hexadecimal(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The kind of a file in the data directory, by its name.
fn kind_of(name: &str) -> Option<Kind> {
    let replaced = name
        .strip_prefix("vault.replaced")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    Some(match name {
        "vault" | "vault.new" | "vault.damaged" => Kind::Vault,
        _ if replaced => Kind::Vault,
        LOCK => Kind::Lock,
        "appearance.toml" => Kind::Appearance,
        SEEN | SEEN_NEW => Kind::UpdateSeen,
        UPDATE_LOCK => Kind::UpdateLock,
        "audit-log.txt" => Kind::AuditExport,
        _ if name.strip_suffix(".txt").is_some_and(hexadecimal) => Kind::LogExport,
        _ => return None,
    })
}

fn log_of(name: &str) -> Option<Kind> {
    let stem = name
        .strip_suffix(".smlog")
        .or_else(|| name.strip_suffix(".lock"))?;
    hexadecimal(stem).then_some(Kind::SessionLog)
}

/// Files and directories.
type Tree = (Vec<PathBuf>, Vec<PathBuf>);

/// Everything below `directory`, when it holds ordinary files and directories
/// only.
fn walk(directory: &Path, depth: u8, found: &mut Tree) -> Result<(), Why> {
    let read = |error: io::Error| Why::Read(error.kind());
    // git goes a few levels down only.
    let depth = depth.checked_sub(1).ok_or(Why::Unrecognised)?;
    for entry in fs::read_dir(directory).map_err(read)? {
        let path = entry.map_err(read)?.path();
        if fs::symlink_metadata(&path).map_err(read)?.is_dir() {
            walk(&path, depth, found)?;
            found.1.push(path);
        } else if inspect(&path)?.is_some() {
            found.0.push(path);
        }
    }
    Ok(())
}

/// What a git operation that was cut off leaves: a directory with at most the
/// bare repository in it, which its `HEAD` shows. The `HEAD` is destroyed
/// last, so that an interrupted run is recognised again.
fn scratch(directory: &Path) -> Result<Tree, Why> {
    let read = |error: io::Error| Why::Read(error.kind());
    let meta = fs::symlink_metadata(directory).map_err(read)?;
    if meta.file_type().is_symlink() {
        return Err(Why::Link);
    }
    for entry in fs::read_dir(directory).map_err(read)? {
        let entry = entry.map_err(read)?;
        if entry.file_name() != "repository" || !entry.file_type().map_err(read)?.is_dir() {
            return Err(Why::Unrecognised);
        }
    }
    let mut found = Tree::default();
    walk(directory, 16, &mut found)?;
    let (files, directories) = &mut found;
    files.sort();
    if !files.is_empty() {
        let head = directory.join("repository").join("HEAD");
        let at = files.iter().position(|file| *file == head);
        let head = files.remove(at.ok_or(Why::Unrecognised)?);
        let mut start = Vec::new();
        File::open(&head)
            .and_then(|file| file.take(4096).read_to_end(&mut start))
            .map_err(read)?;
        if !start.starts_with(b"ref: refs/") && start.iter().any(|&b| b != 0) {
            return Err(Why::Unrecognised);
        }
        files.push(head);
    }
    directories.push(directory.to_owned());
    Ok(found)
}

/// git makes its object files read-only.
fn make_writable(path: &Path) {
    if let Ok(Some(meta)) = inspect(path) {
        let mut permissions = meta.permissions();
        #[cfg(unix)]
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o600);
        #[cfg(not(unix))]
        permissions.set_readonly(false);
        let _ = fs::set_permissions(path, permissions);
    }
}

/// The names in a directory that is really one; `None` when there is nothing.
fn entries(directory: &Path, blocked: &mut Vec<(PathBuf, Why)>) -> Option<Vec<PathBuf>> {
    let why = match fs::symlink_metadata(directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => Why::Read(error.kind()),
        Ok(meta) if meta.file_type().is_symlink() => Why::Link,
        Ok(meta) if !meta.is_dir() => Why::NotAFile,
        Ok(_) => match fs::read_dir(directory).and_then(|read| {
            read.map(|entry| Ok(entry?.path()))
                .collect::<io::Result<Vec<PathBuf>>>()
        }) {
            Ok(mut paths) => {
                paths.sort();
                return Some(paths);
            }
            Err(error) => Why::Read(error.kind()),
        },
    };
    blocked.push((directory.to_owned(), why));
    None
}

fn name_of(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
}

/// Every setting `storage::Appearance` writes.
const APPEARANCE_KEYS: [&str; 5] = ["language", "theme", "text_size", "scrollback", "ssh_config"];

/// Whether the file holds what its name says. All zeros counts: that is what
/// an interrupted run leaves, and there is nothing to lose.
fn content(path: &Path, kind: Kind) -> Result<(), Why> {
    let read = |error: io::Error| Why::Read(error.kind());
    let mut file = File::open(path).map_err(read)?;
    // An empty lock file is not read: Windows refuses that while another handle
    // holds the lock.
    let lock = matches!(kind, Kind::Lock | Kind::UpdateLock)
        || (kind == Kind::SessionLog && name_of(path).ends_with(".lock"));
    if lock && file.metadata().map_err(read)?.len() == 0 {
        return Ok(());
    }
    let mut start = Vec::new();
    Read::by_ref(&mut file)
        .take(4096)
        .read_to_end(&mut start)
        .map_err(read)?;
    let ours = match kind {
        Kind::Vault => start.starts_with(MAGIC),
        Kind::SessionLog if name_of(path).ends_with(".smlog") => start.starts_with(LOG_MAGIC),
        // Lock files are never written to.
        Kind::SessionLog | Kind::Lock | Kind::UpdateLock => start.is_empty(),
        Kind::AuditExport | Kind::LogExport => start.starts_with(EXPORT_HEADER.as_bytes()),
        Kind::UpdateSeen => std::str::from_utf8(&start)
            .is_ok_and(|text| text.is_empty() || text.starts_with(SEEN_KEY)),
        // Recognised by its directory, see `scratch`.
        Kind::GitScratch => true,
        Kind::Appearance => std::str::from_utf8(&start).is_ok_and(|text| {
            text.lines().all(|line| {
                APPEARANCE_KEYS.iter().any(|key| {
                    line.strip_prefix(key)
                        .is_some_and(|rest| rest.starts_with(" = "))
                })
            })
        }),
    };
    if ours || (start.iter().all(|&b| b == 0) && zeros(file)) {
        Ok(())
    } else {
        Err(Why::Unrecognised)
    }
}

/// Everything in the data directory, the program's own and the rest.
pub fn listing(data: &Path) -> Listing {
    let mut found = Listing::default();
    if in_ssh_directory(data) {
        found.blocked.push((data.to_owned(), Why::Shared));
        return found;
    }
    let mut candidates = Vec::new();
    for path in entries(data, &mut found.blocked).unwrap_or_default() {
        if name_of(&path) == LOGS {
            for log in entries(&path, &mut found.blocked).unwrap_or_default() {
                let kind = log_of(name_of(&log));
                candidates.push((log, kind));
            }
        } else if sync::scratch_owner(name_of(&path)).is_some()
            && fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file())
        {
            match scratch(&path) {
                Ok((files, directories)) => {
                    let files = files.into_iter().map(|file| (file, Kind::GitScratch));
                    found.own.extend(files);
                    found.directories.extend(directories);
                }
                Err(why) => found.damaged.push((path, why)),
            }
        } else {
            let kind = kind_of(name_of(&path));
            candidates.push((path, kind));
        }
    }
    for (path, kind) in candidates {
        let Some(kind) = kind else {
            found.unknown.push(path);
            continue;
        };
        // A link or a directory is reported when it is its turn.
        let checked = match inspect(&path) {
            Ok(Some(_)) => content(&path, kind),
            _ => Ok(()),
        };
        match checked {
            Ok(()) => found.own.push((path, kind)),
            Err(why) => found.damaged.push((path, why)),
        }
    }
    found
}

fn in_ssh_directory(path: &Path) -> bool {
    path.components()
        .any(|part| matches!(part, Component::Normal(name) if name.eq_ignore_ascii_case(".ssh")))
}

/// A backup or key file that the program made outside the data directory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Outside {
    pub path: PathBuf,
    pub key_file: bool,
    /// Of what the program made there.
    pub sha256: String,
    /// Still that; only then can it be destroyed.
    pub ours: bool,
}

/// What the vault says was made elsewhere, and whether it is still that.
pub fn outside(data: &Data) -> Vec<Outside> {
    let backups = data.backups.iter().map(|made| (made, false));
    let keys = data.key_files.iter().map(|made| (made, true));
    backups
        .chain(keys)
        .map(|(made, key_file)| {
            let path = PathBuf::from(&made.path);
            Outside {
                ours: still_ours(&path, &made.sha256).is_ok(),
                path,
                key_file,
                sha256: made.sha256.clone(),
            }
        })
        .collect()
}

/// A recorded path may hold something else by now, such as the key file of
/// another vault on another drive.
fn still_ours(path: &Path, sha256: &str) -> Result<(), Why> {
    let Some(meta) = inspect(path)? else {
        return Err(Why::Missing);
    };
    // The record holds the path without links; one now means it moved.
    if fs::canonicalize(path).ok().as_deref() != Some(path)
        || in_ssh_directory(path)
        || meta.len() > MAX_OUTSIDE
    {
        return Err(Why::Changed);
    }
    let content = Zeroizing::new(fs::read(path).map_err(|error| Why::Read(error.kind()))?);
    let zeroed = !content.is_empty() && content.iter().all(|&b| b == 0);
    if zeroed || vault::sha256_hex(&content) == sha256 {
        Ok(())
    } else {
        Err(Why::Changed)
    }
}

/// Nothing but zeros from here on.
fn zeros(mut file: File) -> bool {
    let mut part = [0; 64 * 1024];
    loop {
        match file.read(&mut part) {
            Ok(0) => return true,
            Ok(read) if part[..read].iter().all(|&b| b == 0) => {}
            _ => return false,
        }
    }
}

/// The metadata of an ordinary file with one name; `None` when there is none.
fn inspect(path: &Path) -> Result<Option<Metadata>, Why> {
    let meta = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Why::Read(error.kind())),
        Ok(meta) => meta,
    };
    if meta.file_type().is_symlink() {
        return Err(Why::Link);
    }
    if !meta.is_file() {
        return Err(Why::NotAFile);
    }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&meta) > 1 {
        return Err(Why::Shared);
    }
    Ok(Some(meta))
}

/// Zeros over the whole file, on the disk. The first `keep` bytes go last, so
/// that a file whose overwriting was interrupted is still recognised.
fn overwrite(path: &Path, seen: &Metadata, keep: usize) -> Result<(), Why> {
    let failed = |error: io::Error| Why::Overwrite(error.kind());
    let mut options = OpenOptions::new();
    options.write(true);
    // FILE_FLAG_OPEN_REPARSE_POINT: a link put there meanwhile is not followed.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000);
    let mut file = options.open(path).map_err(failed)?;
    let now = file.metadata().map_err(failed)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Swapped for a link or another file since it was looked at.
        if (now.dev(), now.ino()) != (seen.dev(), seen.ino()) {
            return Err(Why::Swapped);
        }
        // Given a second name since then.
        if now.nlink() > 1 {
            return Err(Why::Shared);
        }
    }
    #[cfg(not(unix))]
    let _ = seen;
    if !now.is_file() {
        return Err(Why::Swapped);
    }
    let length = now.len();
    let keep = length.min(keep as u64);
    let zeros = [0; 64 * 1024];
    for (from, to) in [(keep, length), (0, keep)] {
        file.seek(SeekFrom::Start(from)).map_err(failed)?;
        let mut left = to - from;
        while left > 0 {
            let part = usize::try_from(left).map_or(zeros.len(), |left| left.min(zeros.len()));
            file.write_all(&zeros[..part]).map_err(failed)?;
            left -= part as u64;
        }
        file.sync_all().map_err(failed)?;
    }
    Ok(())
}

/// Overwrite and remove one of our files; true when there was one.
fn destroy_file(path: &Path, keep: usize) -> Result<bool, Why> {
    let Some(meta) = inspect(path)? else {
        return Ok(false);
    };
    let written = overwrite(path, &meta, keep);
    // What is there now is not what was looked at: leave it.
    if let Err(why @ (Why::Swapped | Why::Shared)) = written {
        return Err(why);
    }
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(Why::Remove(error.kind()));
        }
        _ => {}
    }
    written.map(|()| true)
}

/// The start of a file by which it is recognised.
fn mark(path: &Path, kind: Kind) -> usize {
    match kind {
        Kind::Vault => MAGIC.len(),
        Kind::SessionLog if name_of(path).ends_with(".smlog") => LOG_MAGIC.len(),
        Kind::AuditExport | Kind::LogExport => EXPORT_HEADER.len(),
        _ => 0,
    }
}

/// What to destroy.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub places: Places,
    /// The backups and key files the vault knows of.
    pub outside: Vec<Outside>,
    /// The user asked to destroy those too.
    pub outside_too: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Program {
    #[default]
    NotAsked,
    Removed,
    /// Windows: removed by a helper once the program has closed.
    AfterExit,
    /// Something else failed, so it stays to try again.
    Kept,
}

#[derive(Debug, Default)]
pub struct Report {
    pub removed: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, Why)>,
    /// In the data directory but not ours.
    pub left: Vec<PathBuf>,
    /// Backups and key files that were not asked to be destroyed.
    pub kept: Vec<PathBuf>,
    /// Libraries beside the program, which are never removed.
    pub libraries: Vec<PathBuf>,
    pub program: Program,
}

impl Report {
    /// The report as lines for the screen and the terminal.
    pub fn lines(&self, texts: &Texts) -> Vec<String> {
        let shown = |path: &Path| path.display().to_string();
        let mut lines = vec![if self.failed.is_empty() {
            fill(texts.wipe_done, &[&self.removed.len().to_string()])
        } else {
            texts.wipe_incomplete.to_owned()
        }];
        for (path, why) in &self.failed {
            lines.push(fill(
                texts.wipe_failed,
                &[&shown(path), &why.describe(texts)],
            ));
        }
        lines.extend(
            self.left
                .iter()
                .map(|path| fill(texts.wipe_left, &[&shown(path)])),
        );
        lines.extend(
            self.kept
                .iter()
                .map(|path| fill(texts.wipe_kept, &[&shown(path)])),
        );
        lines.extend(
            self.libraries
                .iter()
                .map(|path| fill(texts.wipe_library, &[&shown(path)])),
        );
        let program = match self.program {
            Program::NotAsked => None,
            Program::Removed => Some(texts.wipe_program_removed),
            Program::AfterExit => Some(texts.wipe_program_after),
            Program::Kept => Some(texts.wipe_program_kept),
        };
        lines.extend(program.map(str::to_owned));
        lines
    }
}

/// The phrase has to be typed as shown.
pub fn confirmed(typed: &str, texts: &Texts) -> bool {
    typed.trim() == texts.wipe_phrase
}

/// Another window has the vault open and could write it again.
#[derive(Debug, Eq, PartialEq)]
pub struct InUse;

/// Destroy everything. The vault must not be open in this process.
pub fn destroy(request: &Request) -> Result<Report, InUse> {
    destroy_while(request, &mut || true)
}

/// [`destroy`], stopping before the next file when `go_on` says so; for the
/// tests of an interrupted run.
pub fn destroy_while(request: &Request, go_on: &mut dyn FnMut() -> bool) -> Result<Report, InUse> {
    let data = &request.places.data;
    let found = listing(data);
    let lock = if found.blocked.iter().any(|(path, _)| path == data) {
        None
    } else {
        hold(&data.join(LOCK))?
    };
    // No update may run while the program is being destroyed. Without the
    // lock file one is made, and removed again below.
    let update_lock = data.join(UPDATE_LOCK);
    let real = fs::symlink_metadata(data).is_ok_and(|m| m.is_dir());
    let made = real
        && OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&update_lock)
            .is_ok();
    let _update = if real { hold(&update_lock)? } else { None };
    // A recorded file is named once, as what happens to it.
    let recorded = |path: &Path| {
        let real = fs::canonicalize(path).ok();
        real.is_some_and(|real| request.outside.iter().any(|o| o.path == real))
    };
    let mut report = Report {
        failed: found.blocked.clone(),
        left: found.unknown.clone(),
        libraries: request
            .places
            .program
            .as_deref()
            .map(libraries)
            .unwrap_or_default(),
        ..Report::default()
    };
    report.left.retain(|path| !recorded(path));
    report
        .failed
        .extend(found.damaged.iter().filter(|(p, _)| !recorded(p)).cloned());
    // The keys of the vault go first.
    for (path, kind) in &found.own {
        if *kind != Kind::Vault {
            continue;
        }
        if !go_on() {
            return Ok(report);
        }
        // A failure shows again below, where it is reported.
        if let Ok(Some(meta)) = inspect(path) {
            let _ = overwrite(path, &meta, MAGIC.len());
        }
    }
    // Then what was made elsewhere; the paths came from the vault already.
    for outside in &request.outside {
        if !request.outside_too {
            report.kept.push(outside.path.clone());
            continue;
        }
        if !go_on() {
            return Ok(report);
        }
        let keep = if outside.key_file { 0 } else { MAGIC.len() };
        let done = still_ours(&outside.path, &outside.sha256)
            .and_then(|()| destroy_file(&outside.path, keep));
        match done {
            Ok(true) => report.removed.push(outside.path.clone()),
            Ok(false) => report.failed.push((outside.path.clone(), Why::Missing)),
            Err(why) => report.failed.push((outside.path.clone(), why)),
        }
    }
    // The lock file last.
    let mut own: Vec<&(PathBuf, Kind)> = found.own.iter().collect();
    own.sort_by_key(|(_, kind)| *kind == Kind::Lock);
    let mut lock = Some(lock);
    for (path, kind) in own {
        if !go_on() {
            return Ok(report);
        }
        if *kind == Kind::Lock {
            // Windows keeps a locked file from being written.
            drop(lock.take());
        }
        if *kind == Kind::GitScratch {
            make_writable(path);
        }
        match destroy_file(path, mark(path, *kind)) {
            Ok(true) => report.removed.push(path.clone()),
            Ok(false) => {}
            Err(why) => report.failed.push((path.clone(), why)),
        }
    }
    for directory in &found.directories {
        if !go_on() {
            return Ok(report);
        }
        match fs::remove_dir(directory) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                let why = Why::Remove(error.kind());
                report.failed.push((directory.clone(), why));
            }
            _ => {}
        }
    }
    // Only when empty; what is unknown keeps its directory. Not when something
    // was blocked: behind a link there is nothing of ours to remove.
    if made {
        let _ = fs::remove_file(&update_lock);
    }
    if found.blocked.is_empty() {
        for directory in [data.join(LOGS), data.clone()] {
            let _ = fs::remove_dir(directory);
        }
    }
    if let Some(program) = &request.places.program {
        if !go_on() {
            return Ok(report);
        }
        report.program = if report.failed.is_empty() {
            remove_program(program, &mut report)
        } else {
            Program::Kept
        };
    }
    Ok(report)
}

/// Take the lock of the vault, if there is one, so that no other window can be
/// using it.
fn hold(path: &Path) -> Result<Option<File>, InUse> {
    if !matches!(inspect(path), Ok(Some(_))) {
        return Ok(None);
    }
    // Read-only media cannot be opened for writing, and then nothing can save.
    let Ok(file) = OpenOptions::new().write(true).open(path) else {
        return Ok(None);
    };
    match file.try_lock() {
        Err(TryLockError::WouldBlock) => Err(InUse),
        _ => Ok(Some(file)),
    }
}

/// The program and what an update leaves beside it.
fn program_files(program: &Path) -> Vec<PathBuf> {
    ["", ".old", ".new", ".old.tmp"]
        .iter()
        .map(|suffix| {
            let mut name = program.as_os_str().to_owned();
            name.push(suffix);
            PathBuf::from(name)
        })
        .collect()
}

/// The libraries of the Windows package beside the program. Which of them are
/// this program's cannot be told for certain, so they are named, not removed.
fn libraries(program: &Path) -> Vec<PathBuf> {
    let Some(Ok(beside)) = program.parent().map(fs::read_dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = beside
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            let name = name_of(path).to_ascii_lowercase();
            name.starts_with("aws_lc_fips_")
                && [".dll", ".dll.old", ".dll.new", ".dll.old.tmp"]
                    .iter()
                    .any(|end| name.ends_with(end))
        })
        .collect();
    found.sort();
    found
}

/// What is there now and what will happen to it, for the screen and the
/// terminal alike.
pub fn survey(places: &Places, texts: &Texts) -> Vec<String> {
    let shown = |path: &Path| path.display().to_string();
    let found = listing(&places.data);
    let mut lines: Vec<String> = found.own.iter().map(|(path, _)| shown(path)).collect();
    if let Some(program) = &places.program {
        let there = program_files(program).into_iter();
        lines.extend(
            there
                .filter(|p| fs::symlink_metadata(p).is_ok())
                .map(|p| shown(&p)),
        );
        lines.extend(
            libraries(program)
                .iter()
                .map(|p| fill(texts.wipe_library, &[&shown(p)])),
        );
    }
    lines.extend(
        found
            .unknown
            .iter()
            .map(|p| fill(texts.wipe_left, &[&shown(p)])),
    );
    lines.extend(
        found
            .blocked
            .iter()
            .chain(&found.damaged)
            .map(|(p, why)| fill(texts.wipe_failed, &[&shown(p), &why.describe(texts)])),
    );
    lines
}

/// The program holds no secrets, so it is removed, not overwritten: a running
/// program cannot be written to.
#[cfg(not(windows))]
fn remove_program(program: &Path, report: &mut Report) -> Program {
    let mut state = Program::Removed;
    for path in program_files(program) {
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => match fs::remove_file(&path) {
                Ok(()) => report.removed.push(path),
                Err(error) => {
                    report.failed.push((path, Why::Remove(error.kind())));
                    state = Program::Kept;
                }
            },
            Ok(_) => report.left.push(path),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                report.failed.push((path, Why::Read(error.kind())));
                state = Program::Kept;
            }
        }
    }
    state
}

/// Windows cannot delete a running program: leave a command behind that does it
/// once the program has closed.
#[cfg(windows)]
fn remove_program(program: &Path, report: &mut Report) -> Program {
    let files: Vec<PathBuf> = program_files(program)
        .into_iter()
        .filter(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
        .collect();
    match delete_later(&files) {
        Ok(_) => Program::AfterExit,
        Err(error) => {
            report
                .failed
                .push((program.to_owned(), Why::Remove(error.kind())));
            Program::Kept
        }
    }
}

/// Try for about an hour to delete the files; one that is gone is not looked
/// at again. The paths go in the environment and are filled in only when the
/// command runs (`!name!`), so that nothing in them is read as a command.
#[cfg(windows)]
pub fn delete_later(files: &[PathBuf]) -> io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let system = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .ok_or(io::ErrorKind::NotFound)?
        .join("System32");
    let each: String = (0..files.len())
        .map(|n| {
            let (name, value) = (format!("SSHM_WIPE_{n}"), format!("\"!SSHM_WIPE_{n}!\""));
            format!(
                "(if defined {name} (del /f /q {value} >nul 2>nul & \
                 if not exist {value} set \"{name}=\")) & "
            )
        })
        .collect();
    let gone: String = (0..files.len())
        .map(|n| format!("if not defined SSHM_WIPE_{n} "))
        .collect();
    let script = format!(
        "/d /v:on /c \"for /l %i in (1,1,3600) do @(\"{}\" -n 2 127.0.0.1 >nul & \
         {each}{gone}exit 0)\"",
        system.join("ping.exe").display(),
    );
    let mut command = Command::new(system.join("cmd.exe"));
    command
        .raw_arg(script)
        .current_dir(&system)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    for (n, file) in files.iter().enumerate() {
        command.env(format!("SSHM_WIPE_{n}"), file);
    }
    command.spawn()
}

/// A key of the vault and where it is known to be used.
#[derive(Debug, Eq, PartialEq)]
pub struct KeyUse {
    pub name: String,
    pub public: String,
    /// The host patterns of the key; empty: it may be used for any host.
    pub patterns: String,
    pub hosts: Vec<String>,
}

/// The hosts the vault knows about: sessions in the audit log, recently used,
/// favourites, imported and remembered host keys.
fn known(data: &Data) -> Vec<String> {
    let opened = data.log.iter().filter_map(|entry| {
        let to = entry.what.strip_prefix("session opened: ")?;
        to.rsplit_once('@').map(|(_, host)| host)
    });
    let remembered = data.known_hosts.lines().flat_map(|line| {
        let mut fields = line.split_whitespace();
        let mut hosts = fields.next().unwrap_or_default();
        if hosts.starts_with('@') {
            hosts = fields.next().unwrap_or_default();
        }
        // Hashed names and comments say nothing.
        let readable = !hosts.starts_with(['|', '#']);
        hosts.split(',').filter(move |_| readable).map(|host| {
            host.strip_prefix('[')
                .and_then(|h| h.split_once(']'))
                .map_or(host, |(h, _)| h)
        })
    });
    let mut hosts: Vec<String> = opened
        .chain(remembered)
        .chain(data.recent.iter().map(String::as_str))
        .chain(data.favourites.iter().map(String::as_str))
        .chain(data.imported.iter().map(|host| host.name.as_str()))
        .filter(|host| !host.is_empty())
        .map(str::to_owned)
        .collect();
    hosts.sort();
    hosts.dedup();
    hosts
}

/// For every key: the known hosts it is tried on, so that it can be revoked.
pub fn key_overview(data: &Data) -> Vec<KeyUse> {
    let known = known(data);
    data.keys
        .iter()
        .map(|key| {
            let any = key.hosts.trim().is_empty();
            KeyUse {
                name: key.name.clone(),
                public: key.public.clone(),
                patterns: key.hosts.clone(),
                hosts: known
                    .iter()
                    .filter(|host| any || names(&key.hosts, host, ""))
                    .cloned()
                    .collect(),
            }
        })
        .collect()
}

/// `--destroy`: the same overview and confirmation in a terminal. The caller
/// makes sure that `input` is a terminal. True when all is gone.
pub fn command_line(
    places: &Places,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    texts: &Texts,
) -> io::Result<bool> {
    writeln!(out, "{}", texts.wipe_explain)?;
    for line in survey(places, texts) {
        writeln!(out, "  {line}")?;
    }
    writeln!(out, "{}", texts.wipe_terminal)?;
    writeln!(out, "{}", texts.wipe_limits)?;
    writeln!(out, "{}", fill(texts.wipe_type, &[texts.wipe_phrase]))?;
    out.flush()?;
    let mut typed = String::new();
    input.read_line(&mut typed)?;
    if !confirmed(&typed, texts) {
        writeln!(out, "{}", texts.wipe_cancelled)?;
        return Ok(false);
    }
    let request = Request {
        places: places.clone(),
        ..Request::default()
    };
    let Ok(report) = destroy(&request) else {
        writeln!(out, "{}", texts.vault_in_use)?;
        return Ok(false);
    };
    for line in report.lines(texts) {
        writeln!(out, "{line}")?;
    }
    Ok(report.failed.is_empty())
}

#[cfg(all(test, unix))]
mod checks {
    use super::*;

    /// Between looking and writing the file became another, or got a second
    /// name: nothing is written.
    #[test]
    fn a_swapped_or_linked_file_is_not_written() {
        let dir = std::env::temp_dir().join(format!("wipe-swap-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("dir");
        let (ours, theirs, second) = (dir.join("ours"), dir.join("theirs"), dir.join("second"));
        fs::write(&ours, "ours").expect("write");
        fs::write(&theirs, "theirs").expect("write");
        let seen = fs::symlink_metadata(&ours).expect("seen");
        assert_eq!(overwrite(&theirs, &seen, 0), Err(Why::Swapped));
        fs::hard_link(&ours, &second).expect("link");
        assert_eq!(overwrite(&ours, &seen, 0), Err(Why::Shared));
        assert_eq!(fs::read(&theirs).expect("read"), b"theirs");
        assert_eq!(fs::read(&second).expect("read"), b"ours");
        for file in [ours, theirs, second] {
            fs::remove_file(file).expect("clean");
        }
        fs::remove_dir(dir).expect("clean");
    }
}

/// The Windows helper, tried on a stand-in; the tests elsewhere cannot run it.
#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn the_helper_deletes_once_the_file_is_free() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir =
            std::env::temp_dir().join(format!("wipe helper & %x% %i !y! ^ {}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("stand in.exe");
        std::fs::write(&file, "x").expect("write");
        // Nobody may delete it while it is held, like a running program.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .expect("hold");
        let mut helper = super::delete_later(std::slice::from_ref(&file)).expect("start");
        std::thread::sleep(std::time::Duration::from_secs(3));
        assert!(file.exists());
        drop(held);
        assert!(helper.wait().expect("helper").success());
        assert!(!file.exists());
        std::fs::remove_dir(&dir).expect("empty");
    }
}
