//! #110: log in with a key that only Pageant holds (Windows, run by hand).
//!
//! Load a key in Pageant, let a server accept it and name the server:
//! `PAGEANT_TEST_SERVER=host:port`, `PAGEANT_TEST_USER`, and
//! `PAGEANT_TEST_HOSTKEY` (its public host key). Then run
//! `cargo test --release -p ssh-manager --test pageant -- --ignored`.
#![cfg(windows)]

use std::time::{Duration, Instant};

use ssh_manager::cli::Target;
use ssh_manager::prefs::Language;
use ssh_manager::resolve::{Environment, PAGEANT};
use ssh_manager::session::{Event, Session};

#[test]
#[ignore = "needs Pageant and a server"]
fn logs_in_with_a_key_from_pageant() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let server = var("PAGEANT_TEST_SERVER");
    let (host, port) = server.rsplit_once(':').expect("host:port");
    let user = var("PAGEANT_TEST_USER");

    let home = std::env::temp_dir().join(format!("pageant-test-{}", std::process::id()));
    std::fs::create_dir_all(home.join(".ssh")).expect("home");
    std::fs::write(
        home.join(".ssh/config"),
        format!("Host box\n HostName {host}\n Port {port}\n User {user}\n"),
    )
    .expect("config");
    std::fs::write(
        home.join(".ssh/known_hosts"),
        format!("[{host}]:{port} {}\n", var("PAGEANT_TEST_HOSTKEY")),
    )
    .expect("known_hosts");
    let environment = Environment {
        home: home.clone(),
        local_user: user,
        agent: Some(PAGEANT.to_owned()),
        language: Language::English,
        known_hosts: String::new(),
        keys: Vec::new(),
        passwords: Vec::new(),
        exceptions: Vec::new(),
        vnc_exceptions: Vec::new(),
        profiles: Vec::new(),
        shown: Default::default(),
        read_ssh_config: true,
    };

    let target = Target {
        host: "box".to_owned(),
        ..Target::default()
    };
    let mut session = Session::start(target, environment, (70, 20), || {});
    session
        .input
        .send(b"echo pa\"\"geant-ok\r".to_vec())
        .expect("input");
    let started = Instant::now();
    let mut seen = Vec::new();
    while !String::from_utf8_lossy(&seen).contains("pageant-ok") {
        match session.events.try_recv() {
            Ok(Event::Output(bytes)) => seen.extend(bytes),
            Ok(Event::Encrypted(_)) | Err(_) => std::thread::sleep(Duration::from_millis(10)),
            // Anything else (a password prompt, a refusal) is a failure.
            Ok(_) => panic!("not logged in with the agent"),
        }
        assert!(started.elapsed() < Duration::from_secs(20), "no answer");
    }
    let _ = std::fs::remove_dir_all(home);
}
