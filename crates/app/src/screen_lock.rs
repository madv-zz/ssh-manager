//! Notice that the screen of the computer was locked. On Linux logind keeps
//! that as the `LockedHint` of the session, which the screen lockers of the
//! large desktops set. Elsewhere it is not noticed yet.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How often the session is asked.
pub const EVERY: Duration = Duration::from_secs(5);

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
    /// known. `wake` is called when it becomes locked.
    pub fn new(
        mut probe: impl FnMut() -> Option<bool> + Send + 'static,
        every: Duration,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let flags = Arc::new(Flags::default());
        let seen = Arc::downgrade(&flags);
        std::thread::spawn(move || {
            let mut before = false;
            // Ends when the watcher is dropped.
            while let Some(flags) = seen.upgrade() {
                if flags.armed.load(Ordering::Relaxed) {
                    let now = probe() == Some(true);
                    // Only the change counts: a hint that stays on must not
                    // keep locking what was just opened.
                    if now && !before {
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

    /// True once after the screen became locked, also when it has been
    /// unlocked again in the meantime.
    pub fn take(&self) -> bool {
        self.flags.locked.swap(false, Ordering::Relaxed)
    }
}

/// The watcher of this computer, when there is one.
pub fn system(wake: impl Fn() + Send + 'static) -> Option<ScreenLock> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        use std::path::PathBuf;
        // A fixed path: a program of the same name elsewhere in PATH is not
        // asked.
        let program = PathBuf::from("/usr/bin/loginctl");
        if !program.is_file() {
            return None;
        }
        let user = std::fs::metadata("/proc/self").ok()?.uid();
        let given = std::env::var("XDG_SESSION_ID").ok();
        let mut session = None;
        Some(ScreenLock::new(
            move || {
                // Looked up in the thread, and again as long as it fails.
                if session.is_none() {
                    session = find_session(&program, given.as_deref(), user);
                }
                locked(&program, session.as_deref()?)
            },
            EVERY,
            wake,
        ))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = wake;
        None
    }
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
