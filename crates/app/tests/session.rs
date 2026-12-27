//! A session against a real OpenSSH server (Linux only).
#![cfg(target_os = "linux")]

#[path = "../../ssh/tests/support/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use ssh_manager::cli::Target;
use ssh_manager::session::{Event, Session};
use support::{Server, user};

fn target(server: &Server, key: &str) -> Target {
    Target {
        user: user(),
        host: "127.0.0.1".to_owned(),
        port: server.port,
        key: server.dir.join(key),
    }
}

fn next(session: &mut Session) -> Event {
    let started = Instant::now();
    loop {
        if let Ok(event) = session.events.try_recv() {
            return event;
        }
        assert!(started.elapsed() < Duration::from_secs(15), "no event");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn start(server: &Server, known_hosts: &str) -> Session {
    Session::start(
        target(server, "user-ed25519-0"),
        known_hosts.to_owned(),
        (70, 20),
        || {},
    )
}

fn closing_reason(session: &mut Session) -> String {
    loop {
        match next(session) {
            Event::Closed(reason) => return reason,
            Event::Output(_) => {}
            _ => panic!("unexpected question"),
        }
    }
}

fn read_until(session: &mut Session, wanted: &str) {
    let mut seen = String::new();
    while !seen.contains(wanted) {
        match next(session) {
            Event::Output(bytes) => seen += &String::from_utf8_lossy(&bytes),
            Event::Closed(reason) => panic!("closed: {reason}"),
            _ => panic!("unexpected question"),
        }
    }
}

/// 1A.4 and 1A.6 through the application's own session code.
#[test]
fn asks_once_then_runs_a_shell() {
    let server = Server::start("", ("ed25519", 0));
    server.user_key("ed25519", 0);
    let mut session = start(&server, "");
    let Event::HostKey {
        fingerprint,
        answer,
    } = next(&mut session)
    else {
        panic!("expected the host key question");
    };
    let expected = server
        .host_public_key()
        .fingerprint(ssh::keys::HashAlg::Sha256);
    assert_eq!(fingerprint, expected.to_string());
    answer.send(true).expect("answer");
    session.input.send(b"stty size\r".to_vec()).expect("input");
    read_until(&mut session, "20 70");
    session.size.send((71, 21)).expect("size");
    // The resize and the next command travel separately.
    std::thread::sleep(Duration::from_millis(300));
    session.input.send(b"stty size\r".to_vec()).expect("input");
    read_until(&mut session, "21 71");
    session.input.send(b"exit\r".to_vec()).expect("input");
    assert_eq!(closing_reason(&mut session), "Session ended.");
}

/// 1A.5
#[test]
fn a_changed_or_refused_host_key_ends_the_session() {
    let server = Server::start("", ("ed25519", 0));
    let other = Server::start("", ("ed25519", 0));
    server.user_key("ed25519", 0);

    let wrong = std::fs::read_to_string(other.dir.join("host.pub")).expect("key");
    let mut session = start(&server, &format!("[127.0.0.1]:{} {wrong}", server.port));
    assert!(closing_reason(&mut session).contains("differs"));

    let mut session = start(&server, "");
    let Event::HostKey { answer, .. } = next(&mut session) else {
        panic!("expected the host key question");
    };
    answer.send(false).expect("answer");
    assert_eq!(
        closing_reason(&mut session),
        "The host key was not trusted."
    );
    assert!(!server.log().contains("userauth-request"));
}

#[test]
fn an_encrypted_key_asks_for_its_passphrase() {
    let server = Server::start("", ("ed25519", 0));
    server.user_key("ed25519", 0);
    let key = server.dir.join("user-ed25519-0");
    let changed = std::process::Command::new("ssh-keygen")
        .args(["-q", "-p", "-P", "", "-N", "test passphrase", "-f"])
        .arg(&key)
        .status()
        .expect("ssh-keygen");
    assert!(changed.success());
    let host = std::fs::read_to_string(server.dir.join("host.pub")).expect("key");
    let known = format!("[127.0.0.1]:{} {host}", server.port);

    let mut session = start(&server, &known);
    let Event::Passphrase { answer } = next(&mut session) else {
        panic!("expected the passphrase question");
    };
    answer.send("wrong".to_owned()).expect("answer");
    assert!(closing_reason(&mut session).contains("passphrase"));

    let mut session = start(&server, &known);
    let Event::Passphrase { answer } = next(&mut session) else {
        panic!("expected the passphrase question");
    };
    answer.send("test passphrase".to_owned()).expect("answer");
    session.input.send(b"echo in\r".to_vec()).expect("input");
    read_until(&mut session, "in");
}
