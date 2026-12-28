//! 1I.2: noticing that the screen was locked, with a stand-in for logind.

#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ssh_manager::screen_lock::{ScreenLock, find_session, locked};

/// A `loginctl` that answers the two questions and nothing else.
fn loginctl(name: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("screen-lock-{}-{name}", std::process::id()));
    fs::create_dir_all(&dir).expect("dir");
    let answer = dir.join("answer");
    let program = dir.join("loginctl");
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n\
         'show-user 1000 --property=Display --value') echo c2 ;;\n\
         'show-session c2 --property=LockedHint --value') cat '{}' ;;\n\
         *) exit 1 ;;\nesac\n",
        answer.display()
    );
    fs::write(&program, script).expect("write");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).expect("mode");
    (program, answer)
}

#[test]
fn logind_is_asked_for_the_locked_hint() {
    let (program, answer) = loginctl("hint");
    assert_eq!(find_session(&program, None, 1000).as_deref(), Some("c2"));
    assert_eq!(
        find_session(&program, Some("7"), 1000).as_deref(),
        Some("7")
    );
    // Not handed on as an option.
    assert_eq!(
        find_session(&program, Some("--help"), 1000).as_deref(),
        Some("c2")
    );
    assert_eq!(find_session(&program, None, 1001), None);
    for (said, meant) in [("yes", Some(true)), ("no", Some(false)), ("?", None)] {
        fs::write(&answer, format!("{said}\n")).expect("write");
        assert_eq!(locked(&program, "c2"), meant, "{said}");
    }
    assert_eq!(locked(&program, "other"), None);
    assert_eq!(locked(&program, "-H"), None);
    fs::remove_dir_all(program.parent().expect("parent")).expect("remove");
}

fn wait_until(what: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !what() {
        assert!(Instant::now() < end, "timed out");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn only_a_change_to_locked_counts_and_only_while_armed() {
    let shown = Arc::new(AtomicBool::new(true));
    let asked = Arc::new(AtomicUsize::new(0));
    let woken = Arc::new(AtomicUsize::new(0));
    let (state, count, wake) = (shown.clone(), asked.clone(), woken.clone());
    let watcher = ScreenLock::new(
        move || {
            count.fetch_add(1, Ordering::SeqCst);
            Some(state.load(Ordering::SeqCst))
        },
        Duration::from_millis(2),
        move || {
            wake.fetch_add(1, Ordering::SeqCst);
        },
    );
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(asked.load(Ordering::SeqCst), 0, "nothing to lock");
    let more = || {
        let now = asked.load(Ordering::SeqCst);
        wait_until(|| asked.load(Ordering::SeqCst) > now + 2);
    };
    watcher.arm(true);
    more();
    assert!(watcher.take());
    more();
    assert!(!watcher.take(), "still locked is not locked again");
    // Also not after the vault was closed and opened again.
    watcher.arm(false);
    std::thread::sleep(Duration::from_millis(30));
    watcher.arm(true);
    more();
    assert!(!watcher.take(), "a hint that stays on locks once");
    shown.store(false, Ordering::SeqCst);
    more();
    shown.store(true, Ordering::SeqCst);
    more();
    // Unlocked again before anyone looked.
    shown.store(false, Ordering::SeqCst);
    more();
    assert!(watcher.take());
    assert_eq!(woken.load(Ordering::SeqCst), 2);
}
