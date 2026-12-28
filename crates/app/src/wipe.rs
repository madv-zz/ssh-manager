//! Destroying everything the program owns ("Wipe all", `--destroy`).
//!
//! First the key material: every copy of the vault is overwritten, so that
//! what is left encrypted cannot be read from them. Then the files are
//! overwritten and removed, and the program itself last. Only files that are
//! recognised as the program's own are touched: the fixed names in the data
//! directory, and backups and key files that the vault says the program made.
//! Links and junctions are never followed, and a directory is only removed
//! when it is empty.
//!
//! Overwriting is a single pass of zeros. On flash memory (SSD, USB drive) and
//! on file systems that write elsewhere, old copies can survive it.

use std::fs::{self, File, Metadata, OpenOptions, TryLockError};
use std::io::{self, BufRead, Read, Write};
use std::path::{Component, Path, PathBuf};

use vault::format::MAGIC;

use crate::lang::{Texts, fill};
use crate::resolve::names;
use crate::storage::Data;

const LOGS: &str = "logs";
const LOCK: &str = "vault.lock";
/// The size of a key file the program makes.
const KEY_FILE: u64 = 64;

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
    AuditExport,
    LogExport,
    SessionLog,
}

/// What is in the data directory.
#[derive(Debug, Default)]
pub struct Listing {
    pub own: Vec<(PathBuf, Kind)>,
    /// Not made by the program; never touched.
    pub unknown: Vec<PathBuf>,
    /// The data or log directory is a link or cannot be read: nothing in it is
    /// touched.
    pub blocked: Vec<(PathBuf, Why)>,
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

/// Everything in the data directory, the program's own and the rest.
pub fn listing(data: &Path) -> Listing {
    let mut found = Listing::default();
    if in_ssh_directory(data) {
        found.blocked.push((data.to_owned(), Why::Shared));
        return found;
    }
    for path in entries(data, &mut found.blocked).unwrap_or_default() {
        if name_of(&path) == LOGS {
            for log in entries(&path, &mut found.blocked).unwrap_or_default() {
                match log_of(name_of(&log)) {
                    Some(kind) => found.own.push((log, kind)),
                    None => found.unknown.push(log),
                }
            }
        } else {
            match kind_of(name_of(&path)) {
                Some(kind) => found.own.push((path, kind)),
                None => found.unknown.push(path),
            }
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
    /// Still the file that the program made; only then can it be destroyed.
    pub ours: bool,
}

/// What the vault says was made elsewhere, and whether it is still that.
pub fn outside(data: &Data) -> Vec<Outside> {
    let backups = data.backups.iter().map(|path| (path, false));
    let keys = data.key_files.iter().map(|path| (path, true));
    backups
        .chain(keys)
        .map(|(path, key_file)| {
            let path = PathBuf::from(path);
            let ours = still_ours(&path, key_file);
            Outside {
                path,
                key_file,
                ours,
            }
        })
        .collect()
}

/// A recorded path may hold something else by now.
fn still_ours(path: &Path, key_file: bool) -> bool {
    let Ok(Some(meta)) = inspect(path) else {
        return false;
    };
    // The record holds the path without links; one now means it moved.
    if fs::canonicalize(path).ok().as_deref() != Some(path) || in_ssh_directory(path) {
        return false;
    }
    if key_file {
        return meta.len() == KEY_FILE;
    }
    let mut start = [0; MAGIC.len()];
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    file.read_exact(&mut start).is_ok() && (start == *MAGIC || (start == [0; 8] && zeros(file)))
}

/// Nothing but zeros left: a backup whose destruction was interrupted.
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

/// Zeros over the whole file, on the disk.
fn overwrite(path: &Path, seen: &Metadata) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true);
    // FILE_FLAG_OPEN_REPARSE_POINT: a link put there meanwhile is not followed.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000);
    let mut file = options.open(path)?;
    let now = file.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Swapped for a link or another file since it was looked at.
        if (now.dev(), now.ino()) != (seen.dev(), seen.ino()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    #[cfg(not(unix))]
    let _ = seen;
    if !now.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let zeros = [0; 64 * 1024];
    let mut left = now.len();
    while left > 0 {
        let part = usize::try_from(left).map_or(zeros.len(), |left| left.min(zeros.len()));
        file.write_all(&zeros[..part])?;
        left -= part as u64;
    }
    file.sync_all()
}

/// Overwrite and remove one of our files; true when there was one.
fn destroy_file(path: &Path) -> Result<bool, Why> {
    let Some(meta) = inspect(path)? else {
        return Ok(false);
    };
    let written = overwrite(path, &meta);
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(Why::Remove(error.kind()));
        }
        _ => {}
    }
    written
        .map(|()| true)
        .map_err(|error| Why::Overwrite(error.kind()))
}

/// What to destroy.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub places: Places,
    /// Backups and key files the user asked to destroy too.
    pub outside: Vec<Outside>,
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
    let lock = hold(&found)?;
    let mut report = Report {
        failed: found.blocked.clone(),
        left: found.unknown.clone(),
        ..Report::default()
    };
    // Checked before the first write: afterwards a backup is only zeros.
    let mut targets = Vec::new();
    for outside in &request.outside {
        if still_ours(&outside.path, outside.key_file) {
            targets.push(outside.path.clone());
        } else if fs::symlink_metadata(&outside.path).is_ok() {
            // Something else is there now; it is not ours to destroy.
            report.left.push(outside.path.clone());
        }
    }
    // Backups first: while the vault is whole, an interrupted run still knows
    // where they are.
    let vaults = found.own.iter().filter(|(_, kind)| *kind == Kind::Vault);
    for path in targets.iter().chain(vaults.map(|(path, _)| path)) {
        if !go_on() {
            return Ok(report);
        }
        // A failure shows again below, where it is reported.
        if let Ok(Some(meta)) = inspect(path) {
            let _ = overwrite(path, &meta);
        }
    }
    let others = found
        .own
        .iter()
        .filter(|(_, kind)| *kind != Kind::Lock)
        .map(|(path, _)| path);
    let locks = found.own.iter().filter(|(_, kind)| *kind == Kind::Lock);
    let mut lock = Some(lock);
    for path in targets
        .iter()
        .chain(others)
        .chain(locks.map(|(path, _)| path))
    {
        if !go_on() {
            return Ok(report);
        }
        if name_of(path) == LOCK {
            // Windows keeps a locked file from being written.
            drop(lock.take());
        }
        match destroy_file(path) {
            Ok(true) => report.removed.push(path.clone()),
            Ok(false) => {}
            Err(why) => report.failed.push((path.clone(), why)),
        }
    }
    // Only when empty; what is unknown keeps its directory. Not when something
    // was blocked: behind a link there is nothing of ours to remove.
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
fn hold(found: &Listing) -> Result<Option<File>, InUse> {
    let Some((path, _)) = found.own.iter().find(|(_, kind)| *kind == Kind::Lock) else {
        return Ok(None);
    };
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
    let mut files: Vec<PathBuf> = ["", ".old", ".new"]
        .iter()
        .map(|suffix| {
            let mut name = program.as_os_str().to_owned();
            name.push(suffix);
            PathBuf::from(name)
        })
        .collect();
    // The libraries of the Windows package, loaded while the program runs.
    if cfg!(windows)
        && let Some(Ok(beside)) = program.parent().map(fs::read_dir)
    {
        files.extend(
            beside
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| name_of(p).starts_with("aws_lc_fips_") && name_of(p).ends_with(".dll")),
        );
    }
    files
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

/// Try for about an hour to delete the files. The paths go in the environment,
/// so that nothing in them is read as a command.
#[cfg(windows)]
pub fn delete_later(files: &[PathBuf]) -> io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let system = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .ok_or(io::ErrorKind::NotFound)?
        .join("System32");
    let names: Vec<String> = (0..files.len())
        .map(|n| format!("\"%SSHM_WIPE_{n}%\""))
        .collect();
    let gone: String = names.iter().map(|n| format!("if not exist {n} ")).collect();
    let script = format!(
        "/d /v:off /c \"for /l %i in (1,1,3600) do @(\"{}\" -n 2 127.0.0.1 >nul & \
         del /f /q {} >nul 2>nul & {gone}exit 0)\"",
        system.join("ping.exe").display(),
        names.join(" "),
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
/// makes sure that `input` is a person at a terminal. True when all is gone.
pub fn command_line(
    places: &Places,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    texts: &Texts,
) -> io::Result<bool> {
    writeln!(out, "{}", texts.wipe_explain)?;
    let found = listing(&places.data);
    for (path, _) in &found.own {
        writeln!(out, "  {}", path.display())?;
    }
    if let Some(program) = &places.program {
        writeln!(out, "  {}", program.display())?;
    }
    for path in &found.unknown {
        writeln!(
            out,
            "{}",
            fill(texts.wipe_left, &[&path.display().to_string()])
        )?;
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
        outside: Vec::new(),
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

/// The Windows helper, tried on a stand-in; the tests elsewhere cannot run it.
#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn the_helper_deletes_once_the_file_is_free() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = std::env::temp_dir().join(format!("wipe helper & %x% {}", std::process::id()));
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
