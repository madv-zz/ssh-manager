//! Notice that the screen of the computer was locked, or that the computer
//! was suspended. On Linux logind keeps the first as the `LockedHint` of the
//! session, which the screen lockers of the large desktops set. On Windows the
//! lock screen is the program `LogonUI` running in the session. A suspend is
//! seen afterwards: one tick then took far longer than it should.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// How often the session is asked.
pub const EVERY: Duration = Duration::from_secs(5);
/// A tick this much late means the computer was suspended. A program that was
/// stopped or a clock set forward looks the same and locks too.
const LATE: Duration = Duration::from_secs(10);

/// Whether a tick of `every` that took this long by the two clocks spanned a
/// suspend. The steady clock stands still during one on Linux and goes on on
/// Windows, so the longer of the two counts.
pub fn slept(steady: Duration, wall: Duration, every: Duration) -> bool {
    steady.max(wall) > every + LATE
}

#[derive(Default)]
struct Flags {
    armed: AtomicBool,
    locked: AtomicBool,
}

/// Watches in the background for as long as it lives, and only asks while
/// there is something to lock.
pub struct ScreenLock {
    flags: Arc<Flags>,
}

impl ScreenLock {
    /// `probe` says whether the screen is locked, `None` when that cannot be
    /// known. `wake` is called when it becomes locked,
    /// and after a suspend.
    pub fn new(
        mut probe: impl FnMut() -> Option<bool> + Send + 'static,
        every: Duration,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let flags = Arc::new(Flags::default());
        let seen = Arc::downgrade(&flags);
        std::thread::spawn(move || {
            let mut before = false;
            let mut last = (Instant::now(), SystemTime::now());
            // Ends when the watcher is dropped.
            while let Some(flags) = seen.upgrade() {
                let steady = last.0.elapsed();
                let wall = last.1.elapsed().unwrap_or_default();
                last = (Instant::now(), SystemTime::now());
                if flags.armed.load(Ordering::Relaxed) {
                    let woken = slept(steady, wall, every);
                    let now = probe() == Some(true);
                    // Only the change counts: a hint that stays on must not
                    // keep locking what was just opened.
                    if woken || now && !before {
                        flags.locked.store(true, Ordering::Relaxed);
                        wake();
                    }
                    // Kept while there is nothing to lock.
                    before = now;
                }
                drop(flags);
                std::thread::sleep(every);
            }
        });
        Self { flags }
    }

    /// Whether there is something to lock.
    pub fn arm(&self, armed: bool) {
        self.flags.armed.store(armed, Ordering::Relaxed);
    }

    /// True once after the screen became locked or the computer was suspended,
    /// also when it has been unlocked again in the meantime.
    pub fn take(&self) -> bool {
        self.flags.locked.swap(false, Ordering::Relaxed)
    }
}

/// The watcher of this computer. Where the screen lock cannot be asked for it
/// still notices a suspend.
pub fn system(wake: impl Fn() + Send + 'static) -> ScreenLock {
    ScreenLock::new(probe(), EVERY, wake)
}

#[cfg(target_os = "linux")]
fn probe() -> impl FnMut() -> Option<bool> + Send + 'static {
    use std::os::unix::fs::MetadataExt;
    // A fixed path: a program of the same name elsewhere in PATH is not asked.
    let program = Path::new("/usr/bin/loginctl");
    let user = std::fs::metadata("/proc/self").ok().map(|m| m.uid());
    let given = std::env::var("XDG_SESSION_ID").ok();
    let mut session = None;
    move || {
        if !program.is_file() {
            return None;
        }
        // Looked up in the thread, and again as long as it fails.
        if session.is_none() {
            session = find_session(program, given.as_deref(), user?);
        }
        locked(program, session.as_deref()?)
    }
}

#[cfg(windows)]
fn probe() -> impl FnMut() -> Option<bool> + Send + 'static {
    let mut session = None;
    move || {
        if session.is_none() {
            session = own_session();
        }
        lock_screen(session?)
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn probe() -> impl FnMut() -> Option<bool> + Send + 'static {
    || None
}

/// The lines `tasklist` gives as CSV for the processes that pass `filters`.
#[cfg(windows)]
fn tasklist(filters: &[&str]) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // Not looked up in PATH.
    let root = std::env::var_os("SystemRoot")?;
    let mut command = Command::new(Path::new(&root).join("System32").join("tasklist.exe"));
    command.args(["/FO", "CSV", "/NH"]);
    for filter in filters {
        command.args(["/FI", filter]);
    }
    let out = command.creation_flags(CREATE_NO_WINDOW).output().ok()?;
    // Only the quoted names are read, which are ASCII in every code page.
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The Windows session this program runs in.
#[cfg(windows)]
pub fn own_session() -> Option<u32> {
    let filter = format!("PID eq {}", std::process::id());
    session_column(&tasklist(&[&filter])?)
}

/// Whether the lock screen is up in that session, `None` when that cannot be
/// asked.
#[cfg(windows)]
pub fn lock_screen(session: u32) -> Option<bool> {
    let filter = format!("SESSION eq {session}");
    Some(lists_logon_screen(&tasklist(&[
        "IMAGENAME eq LogonUI.exe",
        &filter,
    ])?))
}

/// The session number in a line of `tasklist` as CSV: name, process, session
/// name, session number, memory.
pub fn session_column(csv: &str) -> Option<u32> {
    csv.lines().next()?.split("\",\"").nth(3)?.parse().ok()
}

/// With nothing to list `tasklist` writes a sentence in the language of the
/// system, so only a line that starts with the name counts.
pub fn lists_logon_screen(csv: &str) -> bool {
    csv.lines().any(|line| {
        line.split(',')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("\"LogonUI.exe\""))
    })
}

/// Anything that could be read as an option is not a session.
fn session_id(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric())).then(|| text.to_owned())
}

fn ask(program: &Path, arguments: &[&str]) -> Option<String> {
    let out = Command::new(program).args(arguments).output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

/// The session of this program, or else the graphical one of the user: a
/// program started by the desktop does not always carry a session number.
pub fn find_session(program: &Path, given: Option<&str>, user: u32) -> Option<String> {
    if let Some(session) = given.and_then(session_id) {
        return Some(session);
    }
    let user = user.to_string();
    session_id(&ask(
        program,
        &["show-user", &user, "--property=Display", "--value"],
    )?)
}

/// `None` when logind cannot say.
pub fn locked(program: &Path, session: &str) -> Option<bool> {
    let session = session_id(session)?;
    let answer = ask(
        program,
        &["show-session", &session, "--property=LockedHint", "--value"],
    )?;
    match answer.trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}
