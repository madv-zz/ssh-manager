//! 1I.2: noticing a suspend, and reading what Windows says about its lock
//! screen.

use std::time::Duration;

use ssh_manager::screen_lock::{lists_logon_screen, session_column, slept};

#[test]
fn a_late_tick_is_a_suspend() {
    let every = Duration::from_secs(5);
    let late = Duration::from_secs(16);
    assert!(!slept(every, every, every));
    assert!(!slept(Duration::from_secs(15), every, every));
    // Linux: only the wall clock ran on. Windows: both did.
    assert!(slept(every, late, every));
    assert!(slept(late, every, every));
}

#[test]
fn tasklist_lines_are_read() {
    let line = "\"LogonUI.exe\",\"812\",\"Console\",\"2\",\"41,204 K\"\r\n";
    assert!(lists_logon_screen(line));
    assert_eq!(session_column(line), Some(2));
    let none = "INFO: No tasks are running which match the specified criteria.\r\n";
    assert!(!lists_logon_screen(none));
    assert_eq!(session_column(none), None);
}

/// The real `tasklist`; whether the screen is locked is not ours to say.
#[cfg(windows)]
#[test]
fn windows_can_be_asked() {
    use ssh_manager::screen_lock::{lock_screen, own_session};

    let session = own_session().expect("session");
    assert!(lock_screen(session).is_some());
}
