//! A list in `hosts.toml` in a git repository, reached over SSH.
//!
//! The installed git does the work, on a repository that lives only for the
//! one operation. What it downloads is hostile: nothing is ever checked out,
//! so submodules, links, attributes and filters of the repository have no
//! effect. git runs without the settings of the user or the system, without
//! hooks or credential helpers, and may only speak SSH, through a program the
//! caller names.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::file::{LIST_NAME, apply};
use crate::format::{List, MAX_BYTES};
use crate::{Edit, Error, Source};

/// For one git command.
const TIMEOUT: Duration = Duration::from_secs(120);
/// What a repository may take on this computer before git is stopped.
const MAX_SCRATCH: u64 = 64 * 1024 * 1024;
const MAX_SAID: usize = 4096;
/// The largest single allocation of git and each program it starts, a limit
/// of git itself: a small pack can announce an object of many gigabytes.
const MAX_ALLOCATION: &str = "256m";
/// On Linux the address space of git, and of each program it starts, is also
/// limited by the system: to 1 GiB (`ulimit -v` counts in KiB). A lower limit
/// that is there already stays.
#[cfg(target_os = "linux")]
const LIMITED: &str = "now=$(ulimit -v); \
    [ \"$now\" != unlimited ] && [ \"$now\" -le 1048576 ] || ulimit -v 1048576 || exit 126; \
    exec \"$0\" \"$@\"";

#[cfg(windows)]
const NOWHERE: &str = "NUL";
#[cfg(not(windows))]
const NOWHERE: &str = "/dev/null";

/// Where a repository is: `ssh://[user@]host[:port]/path` or `user@host:path`,
/// with `#branch` after it for another branch than the server's own.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Remote {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    /// As the server gets it.
    pub path: String,
    pub branch: Option<String>,
    scp: bool,
}

fn only(text: &str, extra: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

impl Remote {
    /// Anything else is refused: other protocols, remote helpers, passwords,
    /// and whatever could be read as an option.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let wrong = || Error::Invalid {
            host: None,
            field: "the repository address",
        };
        let (text, branch) = match text.split_once('#') {
            Some((text, branch)) => (text, Some(branch)),
            None => (text, None),
        };
        if let Some(branch) = branch
            && (!only(branch, "._-/")
                || branch.starts_with('/')
                || branch.ends_with('/')
                || branch.contains("..")
                || branch.contains("//"))
        {
            return Err(wrong());
        }
        let scp = !text.starts_with("ssh://");
        let (user, host, port, path) = if let Some(rest) = text.strip_prefix("ssh://") {
            let at = rest.find('/').ok_or_else(wrong)?;
            let (authority, path) = rest.split_at(at);
            let (user, server) = match authority.split_once('@') {
                Some((user, server)) => (Some(user), server),
                None => (None, authority),
            };
            let (host, port) = if server.starts_with('[') {
                let end = server.find(']').ok_or_else(wrong)?;
                let (host, after) = server.split_at(end + 1);
                match after {
                    "" => (host, None),
                    _ => (host, Some(after.strip_prefix(':').ok_or_else(wrong)?)),
                }
            } else {
                match server.split_once(':') {
                    Some((host, port)) => (host, Some(port)),
                    None => (server, None),
                }
            };
            let port = match port {
                Some(port) => Some(port.parse().ok().filter(|&p| p != 0).ok_or_else(wrong)?),
                None => None,
            };
            (user, host, port, path)
        } else {
            let (user, rest) = text.split_once('@').ok_or_else(wrong)?;
            let (host, path) = rest.split_once(':').ok_or_else(wrong)?;
            (Some(user), host, None, path)
        };
        let host_ok = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            Some(address) => !scp && only(address, ":."),
            None => only(host, ".-_"),
        };
        if !user.is_none_or(|user| only(user, "._-")) || !host_ok || !only(path, "/._-~+") {
            return Err(wrong());
        }
        Ok(Self {
            user: user.map(str::to_owned),
            host: host.to_owned(),
            port,
            path: path.to_owned(),
            branch: branch.map(str::to_owned),
            scp,
        })
    }

    /// The host without the brackets of an IPv6 address.
    pub fn host_name(&self) -> &str {
        self.host.trim_start_matches('[').trim_end_matches(']')
    }

    /// The address as git gets it, built from the checked parts only.
    fn url(&self) -> String {
        let user = self
            .user
            .as_ref()
            .map(|user| format!("{user}@"))
            .unwrap_or_default();
        if self.scp {
            return format!("{user}{}:{}", self.host, self.path);
        }
        let port = self.port.map(|port| format!(":{port}")).unwrap_or_default();
        format!("ssh://{user}{}{port}{}", self.host, self.path)
    }
}

/// How git reaches the server.
#[derive(Clone, Debug)]
pub struct Ssh {
    /// Started by git as `ssh` would be: `[-p PORT] [USER@]HOST COMMAND`.
    pub program: PathBuf,
    /// Extra variables for that program.
    pub environment: Vec<(OsString, OsString)>,
}

/// Stops the operations it was given to, from any thread and for good: git
/// and everything it started are killed and the temporary repository is
/// removed before the operation returns.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    fn check(&self) -> Result<(), Error> {
        if self.cancelled() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct GitSource {
    remote: Remote,
    ssh: Ssh,
    scratch: PathBuf,
    cancel: Cancel,
}

impl Source for GitSource {
    fn fetch(&self) -> Result<List, Error> {
        Ok(self.open()?.list)
    }
}

/// A repository holding the newest commit of the branch.
struct Fetched {
    work: Work,
    branch: String,
    commit: String,
    mode: String,
    list: List,
}

impl GitSource {
    /// `scratch` is an existing directory for the temporary repository.
    pub fn new(remote: Remote, ssh: Ssh, scratch: &Path) -> Self {
        Self {
            remote,
            ssh,
            scratch: scratch.to_owned(),
            cancel: Cancel::default(),
        }
    }

    /// Let `cancel` stop what this source does.
    #[must_use]
    pub fn cancelled_by(mut self, cancel: Cancel) -> Self {
        self.cancel = cancel;
        self
    }

    /// Add one commit with the edits, all or none, and push it. Nothing is
    /// forced: a server that has moved on refuses it. `user` is the author and
    /// is only checked by this program, see [`crate::Access`].
    ///
    /// Cancelled before the push started it ends with [`Error::Cancelled`];
    /// during the push with [`Error::Unconfirmed`], for the server may have
    /// taken the commit already.
    pub fn publish(&self, user: &str, edits: &[Edit]) -> Result<List, Error> {
        let Fetched {
            work,
            branch,
            commit,
            mode,
            list,
        } = self.open()?;
        let new = apply(&list, user, edits)?;
        if new == list {
            return Ok(new);
        }
        let blob = work.line(
            &["hash-object", "-w", "--stdin"],
            Some(new.to_toml()?.into_bytes()),
        )?;
        work.line(&["read-tree", &commit], None)?;
        let entry = format!("{mode},{blob},{LIST_NAME}");
        work.line(&["update-index", "--add", "--cacheinfo", &entry], None)?;
        let tree = work.line(&["write-tree"], None)?;
        let message = format!("Update {LIST_NAME}");
        let mut author: String = user
            .chars()
            .filter(|c| !c.is_control() && !"<>".contains(*c))
            .collect();
        if author.trim().is_empty() {
            author = "unknown".to_owned();
        }
        let next = work.commit(
            &["commit-tree", &tree, "-p", &commit, "-m", &message],
            &author,
        )?;
        let to = format!("{next}:refs/heads/{branch}");
        let url = self.remote.url();
        self.cancel.check()?;
        // From here on a stop does not say what the server did.
        let unknown = |error| {
            if self.cancel.cancelled() {
                Error::Unconfirmed
            } else {
                error
            }
        };
        let done = work
            .run(
                work.git(&["push", "--porcelain", "--no-verify", "--", &url, &to]),
                None,
            )
            .map_err(unknown)?;
        if done.success {
            return Ok(new);
        }
        let report = String::from_utf8_lossy(&done.output);
        if report.contains("(fetch first)") || report.contains("(non-fast-forward)") {
            return Err(Error::Changed);
        }
        Err(unknown(Error::Git(shown(
            &[&done.output[..], &done.said[..]].concat(),
        ))))
    }

    fn open(&self) -> Result<Fetched, Error> {
        let work = Work::new(&self.scratch, &self.ssh, &self.cancel)?;
        work.line(&["init", "--quiet", "--bare", "--template="], None)?;
        let url = self.remote.url();
        let branch = match &self.remote.branch {
            Some(branch) => branch.clone(),
            None => {
                let heads = work.text(&["ls-remote", "--symref", "--", &url, "HEAD"])?;
                let branch = heads.lines().find_map(|line| {
                    let name = line.strip_prefix("ref: refs/heads/")?;
                    name.strip_suffix("\tHEAD")
                });
                // The server chose this name; hold it to the same rules.
                let branch = branch.ok_or_else(|| Error::Git("no default branch".to_owned()))?;
                let checked = Remote::parse(&format!("u@h:p#{branch}"))?;
                checked.branch.unwrap_or_default()
            }
        };
        let from = format!("refs/heads/{branch}");
        work.line(
            &[
                "fetch",
                "--quiet",
                "--depth=1",
                "--no-tags",
                "--no-recurse-submodules",
                "--",
                &url,
                &from,
            ],
            None,
        )?;
        let commit = work.line(&["rev-parse", "--verify", "FETCH_HEAD^{commit}"], None)?;
        let entry = work.text(&["ls-tree", &commit, "--", LIST_NAME])?;
        let mut fields = entry.split_whitespace();
        let (mode, kind, blob) = (fields.next(), fields.next(), fields.next());
        let (Some(mode), Some(kind), Some(blob)) = (mode, kind, blob) else {
            return Err(Error::Io(io::ErrorKind::NotFound.into()));
        };
        // Not a link (120000), a directory or a submodule.
        if kind != "blob" || !matches!(mode, "100644" | "100755") {
            return Err(Error::Invalid {
                host: None,
                field: "a link or other special file as list",
            });
        }
        let size: u64 = work
            .line(&["cat-file", "-s", blob], None)?
            .parse()
            .map_err(|_| Error::Syntax(None))?;
        if size > MAX_BYTES as u64 {
            return Err(Error::TooLarge);
        }
        let list = List::from_toml(&work.output(&["cat-file", "blob", blob], None)?)?;
        let mode = mode.to_owned();
        Ok(Fetched {
            work,
            branch,
            commit,
            mode,
            list,
        })
    }
}

/// git from the absolute entries of `PATH` only: never one lying beside this
/// program or in the current directory.
fn find_git() -> Result<PathBuf, Error> {
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(name))
        .find(|file| file.is_file())
        .ok_or(Error::NoGit)
}

struct Done {
    success: bool,
    output: Vec<u8>,
    said: Vec<u8>,
}

/// The temporary directory of one operation, removed again afterwards.
struct Work {
    directory: PathBuf,
    git: PathBuf,
    ssh: Ssh,
    cancel: Cancel,
}

impl Drop for Work {
    fn drop(&mut self) {
        remove(&self.directory);
    }
}

/// Remove a temporary repository. A process that was just stopped may still
/// hold a file in it (Windows), so it is tried a few times.
fn remove(directory: &Path) {
    for _ in 0..20 {
        match fs::remove_dir_all(directory) {
            Ok(()) => break,
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Remove the temporary repositories in `scratch` of processes that are gone:
/// they were stopped before they could do it. Those of this program and of
/// another one that still runs stay, and so does anything that holds more than
/// a repository.
pub fn remove_leftovers(scratch: &Path) {
    let Ok(entries) = fs::read_dir(scratch) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(process) = name.to_str().and_then(process_of) else {
            continue;
        };
        // Not `metadata`, which would follow a link.
        let directory = entry.file_type().is_ok_and(|kind| kind.is_dir());
        let only_git = fs::read_dir(entry.path()).is_ok_and(|mut inside| {
            inside.all(|item| item.is_ok_and(|item| item.file_name() == "repository"))
        });
        if directory && only_git && process != std::process::id() && !runs(process) {
            remove(&entry.path());
        }
    }
}

/// The process in a name `git-PROCESS-COUNT-TIME`.
fn process_of(name: &str) -> Option<u32> {
    let parts: Vec<&str> = name.strip_prefix("git-")?.split('-').collect();
    let digits = |part: &&str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if parts.len() != 3 || !parts.iter().all(digits) {
        return None;
    }
    parts[0].parse().ok()
}

/// Whether there is a process with this number; yes when that cannot be told.
#[cfg(target_os = "linux")]
fn runs(process: u32) -> bool {
    let processes = Path::new("/proc");
    !processes.join("self").exists() || processes.join(process.to_string()).exists()
}

#[cfg(windows)]
fn runs(process: u32) -> bool {
    let filter = format!("PID eq {process}");
    system("tasklist.exe")
        .args(["/FI", &filter, "/NH", "/FO", "CSV"])
        .output()
        .map_or(true, |done| {
            !done.status.success()
                || String::from_utf8_lossy(&done.stdout).contains(&format!("\"{process}\""))
        })
}

#[cfg(not(any(target_os = "linux", windows)))]
fn runs(_: u32) -> bool {
    true
}

/// A program of Windows itself, by its full path and without a window.
#[cfg(windows)]
fn system(name: &str) -> Command {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let mut command = Command::new(Path::new(&root).join("System32").join(name));
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    command
}

/// Stop git and everything it started, before git is waited for: until then
/// its number cannot be given to another process.
fn stop(child: &mut Child) {
    // git leads a process group of its own; std cannot signal a group.
    #[cfg(unix)]
    let _ = Command::new("/bin/sh")
        .args(["-c", "kill -s KILL -- \"-$0\""])
        .arg(child.id().to_string())
        .status();
    #[cfg(windows)]
    let _ = system("taskkill.exe")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .output();
    let _ = child.kill();
    let _ = child.wait();
}

impl Work {
    fn new(parent: &Path, ssh: &Ssh, cancel: &Cancel) -> Result<Self, Error> {
        cancel.check()?;
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let git = find_git()?;
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let directory = parent.join(format!(
            "git-{}-{}-{time}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        #[cfg(unix)]
        let builder = {
            let mut builder = fs::DirBuilder::new();
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder
        };
        #[cfg(not(unix))]
        let builder = fs::DirBuilder::new();
        // Fails when it is there already, so nothing planted is used.
        builder.create(&directory)?;
        Ok(Self {
            directory,
            git,
            ssh: ssh.clone(),
            cancel: cancel.clone(),
        })
    }

    /// git with an environment and settings of our own only.
    fn git(&self, arguments: &[&str]) -> Command {
        // The shell only sets the limit and becomes git: the path and the
        // arguments are passed on as they are, never read as shell text.
        #[cfg(target_os = "linux")]
        let mut command = {
            let mut shell = Command::new("/bin/sh");
            shell.args(["-c", LIMITED]).arg(&self.git);
            shell
        };
        #[cfg(not(target_os = "linux"))]
        let mut command = Command::new(&self.git);
        command.env_clear().current_dir(&self.directory);
        for name in ["PATH", "SystemRoot", "windir", "TEMP", "TMP", "TMPDIR"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let own = self.directory.as_os_str();
        let set: [(&str, &OsStr); 15] = [
            ("GIT_DIR", OsStr::new("repository")),
            ("GIT_ALLOC_LIMIT", OsStr::new(MAX_ALLOCATION)),
            ("HOME", own),
            ("XDG_CONFIG_HOME", own),
            ("GIT_CONFIG_NOSYSTEM", OsStr::new("1")),
            ("GIT_CONFIG_SYSTEM", OsStr::new(NOWHERE)),
            ("GIT_CONFIG_GLOBAL", OsStr::new(NOWHERE)),
            ("GIT_ATTR_NOSYSTEM", OsStr::new("1")),
            ("GIT_TERMINAL_PROMPT", OsStr::new("0")),
            ("GIT_ALLOW_PROTOCOL", OsStr::new("ssh")),
            ("GIT_NO_REPLACE_OBJECTS", OsStr::new("1")),
            ("GIT_SSH", self.ssh.program.as_os_str()),
            ("GIT_SSH_VARIANT", OsStr::new("ssh")),
            ("LC_ALL", OsStr::new("C")),
            ("TZ", OsStr::new("UTC")),
        ];
        command.envs(set);
        command.envs(self.ssh.environment.iter().map(|(k, v)| (k, v)));
        for setting in [
            &format!("core.hooksPath={NOWHERE}"),
            "core.fsmonitor=false",
            "credential.helper=",
            "protocol.version=0",
            "transfer.fsckObjects=true",
            "fetch.recurseSubmodules=false",
            "gc.auto=0",
            "maintenance.auto=false",
            // Every thread reserves address space of its own.
            "pack.threads=1",
        ] {
            command.args(["-c", setting]);
        }
        command.args(arguments);
        // So that all of it can be stopped at once, see `stop`.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
        command
    }

    fn commit(&self, arguments: &[&str], author: &str) -> Result<String, Error> {
        let mut command = self.git(arguments);
        let email = "noreply@example.com";
        command
            .env("GIT_AUTHOR_NAME", author)
            .env("GIT_AUTHOR_EMAIL", email)
            .env("GIT_COMMITTER_NAME", author)
            .env("GIT_COMMITTER_EMAIL", email);
        first_line(&succeeded(self.run(command, None)?)?)
    }

    fn output(&self, arguments: &[&str], input: Option<Vec<u8>>) -> Result<Vec<u8>, Error> {
        succeeded(self.run(self.git(arguments), input)?)
    }

    fn text(&self, arguments: &[&str]) -> Result<String, Error> {
        String::from_utf8(self.output(arguments, None)?).map_err(|_| Error::Syntax(None))
    }

    fn line(&self, arguments: &[&str], input: Option<Vec<u8>>) -> Result<String, Error> {
        first_line(&self.output(arguments, input)?)
    }

    fn run(&self, mut command: Command, input: Option<Vec<u8>>) -> Result<Done, Error> {
        command
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        self.cancel.check()?;
        let mut child = command.spawn()?;
        if let (Some(input), Some(mut into)) = (input, child.stdin.take()) {
            thread::spawn(move || into.write_all(&input));
        }
        let output = collect(child.stdout.take(), MAX_BYTES + 1);
        let said = collect(child.stderr.take(), MAX_SAID);
        let started = Instant::now();
        let mut looked = started;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            let large = looked.elapsed() > Duration::from_millis(200) && {
                looked = Instant::now();
                size(&self.directory) > MAX_SCRATCH
            };
            let cancelled = self.cancel.cancelled();
            if cancelled || large || started.elapsed() > TIMEOUT {
                stop(&mut child);
                return Err(if cancelled {
                    Error::Cancelled
                } else if large {
                    Error::TooLarge
                } else {
                    Error::Io(io::ErrorKind::TimedOut.into())
                });
            }
            thread::sleep(Duration::from_millis(10));
        };
        if size(&self.directory) > MAX_SCRATCH {
            return Err(Error::TooLarge);
        }
        // It failed because its connection was closed under it.
        if !status.success() && self.cancel.cancelled() {
            return Err(Error::Cancelled);
        }
        // A process that git started may keep a pipe open; do not wait on it.
        let wait = Duration::from_secs(5);
        Ok(Done {
            success: status.success(),
            output: output.recv_timeout(wait).unwrap_or_default(),
            said: said.recv_timeout(wait).unwrap_or_default(),
        })
    }
}

/// Keep at most `most` bytes, and read the rest away so that git can end.
fn collect(from: Option<impl Read + Send + 'static>, most: usize) -> Receiver<Vec<u8>> {
    let (send, receive) = channel();
    thread::spawn(move || {
        let mut kept = Vec::new();
        if let Some(mut from) = from {
            let _ = (&mut from).take(most as u64).read_to_end(&mut kept);
            let _ = io::copy(&mut from, &mut io::sink());
        }
        let _ = send.send(kept);
    });
    receive
}

fn size(directory: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(directory) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|entry| Some((entry.path(), entry.metadata().ok()?)))
        .map(|(path, meta)| {
            if meta.is_dir() {
                size(&path)
            } else {
                meta.len()
            }
        })
        .sum()
}

/// What a server or git said, fit to show.
fn shown(said: &[u8]) -> String {
    let text = String::from_utf8_lossy(said);
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(300)
        .collect();
    text.trim().to_owned()
}

fn succeeded(done: Done) -> Result<Vec<u8>, Error> {
    if done.success {
        Ok(done.output)
    } else {
        Err(Error::Git(shown(&done.said)))
    }
}

fn first_line(output: &[u8]) -> Result<String, Error> {
    let text = std::str::from_utf8(output).map_err(|_| Error::Syntax(None))?;
    Ok(text.lines().next().unwrap_or_default().to_owned())
}
