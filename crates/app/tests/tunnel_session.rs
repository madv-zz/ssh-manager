//! Tunnels of the application's own session against a real OpenSSH server
//! (Linux only).
#![cfg(target_os = "linux")]

#[path = "../../ssh/tests/support/mod.rs"]
mod support;

use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use ssh::x11::{Cookie, Display, Local};
use ssh_manager::cli::{Listed, Target};
use ssh_manager::prefs::Language;
use ssh_manager::resolve::Environment;
use ssh_manager::session::{Event, Session};
use ssh_manager::tunnels::{Command, Link, Running, X11, X11State};
use support::{Server, user};

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.local_addr().expect("address").port()
}

/// A home with a `Host box` that reaches `server` and has these lines too.
fn home(server: &Server, lines: &str) -> Environment {
    let home = server.dir.join("home");
    std::fs::create_dir_all(home.join(".ssh")).expect("home");
    server.user_key("ed25519", 0);
    let config = format!(
        "Host box\n HostName 127.0.0.1\n Port {}\n IdentityFile {}\n{lines}",
        server.port,
        server.dir.join("user-ed25519-0").display()
    );
    std::fs::write(home.join(".ssh/config"), config).expect("config");
    let key = std::fs::read_to_string(server.dir.join("host.pub")).expect("key");
    std::fs::write(
        home.join(".ssh/known_hosts"),
        format!("[127.0.0.1]:{} {key}", server.port),
    )
    .expect("known_hosts");
    Environment {
        home,
        local_user: user(),
        agent: None,
        language: Language::English,
        known_hosts: String::new(),
        keys: Vec::new(),
        passwords: Vec::new(),
        exceptions: Vec::new(),
        vnc_exceptions: Vec::new(),
        profiles: Vec::new(),
        shown: Default::default(),
        read_ssh_config: true,
    }
}

fn start(environment: &Environment, listed: Option<Listed>, x11: X11) -> Session {
    let target = Target {
        host: "box".to_owned(),
        listed,
        ..Target::default()
    };
    Session::start_with_x11(target, environment.clone(), (70, 20), x11, || {})
}

/// The link of the session, and what the terminal showed before it.
fn link(session: &mut Session) -> (Box<Link>, String) {
    let started = Instant::now();
    let mut seen = String::new();
    loop {
        match session.events.try_recv() {
            Ok(Event::Tunnels(link)) => return (link, seen),
            Ok(Event::Output(bytes)) => seen += &String::from_utf8_lossy(&bytes),
            Ok(Event::Closed(reason)) => panic!("closed: {reason}"),
            Ok(Event::Encrypted(_)) => {}
            Ok(_) => panic!("unexpected question"),
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
        assert!(started.elapsed() < Duration::from_secs(15), "no link");
    }
}

/// Wait for a state, reading output so that the session is not held back.
fn until(session: &mut Session, what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        while session.events.try_recv().is_ok() {}
        assert!(started.elapsed() < Duration::from_secs(15), "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Whether the far end of the tunnel, the SSH server itself, answers.
fn answers(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let mut banner = [0; 4];
    stream.read_exact(&mut banner).is_ok() && &banner == b"SSH-"
}

#[test]
fn a_forward_runs_only_when_asked_and_ends_with_the_session() {
    let server = Server::start("", ("ed25519", 0));
    let (port, open) = (free_port(), free_port());
    let environment = home(
        &server,
        &format!(
            " LocalForward {port} 127.0.0.1:{0}\n LocalForward *:{open} 127.0.0.1:{0}\n",
            server.port
        ),
    );
    // Also for a host that a list names: it gets no more than a click gives.
    let mut session = start(&environment, Some(Listed::default()), X11::Off);
    let (link, _) = link(&mut session);
    assert_eq!(link.forwards.len(), 2);
    assert_eq!(link.x11, X11State::Off);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        TcpStream::connect(("127.0.0.1", port)).is_err(),
        "by itself"
    );
    assert!(
        TcpStream::connect(("127.0.0.1", open)).is_err(),
        "by itself"
    );

    // Without the yes an exposed forward does not start.
    for (index, exposed_ok) in [(1, false), (0, false)] {
        link.commands
            .send(Command::Start { index, exposed_ok })
            .expect("command");
    }
    let states = link.states.clone();
    let running = |index: usize| matches!(states.borrow()[index], Running::Active { .. });
    until(&mut session, "not started", || running(0));
    assert!(answers(port));
    assert_eq!(link.states.borrow()[1], Running::Idle);
    assert!(TcpStream::connect(("127.0.0.1", open)).is_err(), "no yes");

    link.commands.send(Command::Stop(0)).expect("command");
    until(&mut session, "not stopped", || {
        link.states.borrow()[0] == Running::Idle
    });
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());

    link.commands
        .send(Command::Start {
            index: 0,
            exposed_ok: false,
        })
        .expect("command");
    until(&mut session, "not started again", || running(0));
    assert!(answers(port));
    drop(session);
    let started = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_ok() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "still listening"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_taken_port_is_said() {
    let server = Server::start("", ("ed25519", 0));
    let taken = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = taken.local_addr().expect("address").port();
    let environment = home(
        &server,
        &format!(" LocalForward {port} 127.0.0.1:{}\n", server.port),
    );
    let mut session = start(&environment, None, X11::Off);
    let (link, _) = link(&mut session);
    link.commands
        .send(Command::Start {
            index: 0,
            exposed_ok: false,
        })
        .expect("command");
    until(&mut session, "no failure", || {
        matches!(link.states.borrow()[0], Running::Failed(_))
    });
}

#[test]
fn x11_is_on_when_the_server_takes_it() {
    let server = Server::start(
        "X11Forwarding yes\nXAuthLocation {dir}/xauth",
        ("ed25519", 0),
    );
    // The server only has to believe it could write the cookie down.
    let script = server.dir.join("xauth");
    std::fs::write(&script, "#!/bin/sh\ncat >/dev/null\n").expect("script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).expect("mode");
    let environment = home(&server, "");
    let local = Local {
        display: Display::socket(server.dir.join("x")),
        cookie: Some(Cookie::from([1; 16])),
    };
    let mut session = start(&environment, None, X11::On(Some(local)));
    let (link, seen) = link(&mut session);
    assert_eq!(link.x11, X11State::On);
    assert!(seen.contains("on (trusted)"), "{seen:?}");
}

#[test]
fn x11_says_what_became_of_it() {
    // This server does not forward X11.
    let server = Server::start("", ("ed25519", 0));
    let environment = home(&server, "");
    let local = Local {
        display: Display::socket(server.dir.join("x")),
        cookie: Some(Cookie::from([1; 16])),
    };
    for (x11, state, said) in [
        (
            X11::On(Some(local)),
            X11State::Refused,
            "refused by the server",
        ),
        (X11::On(None), X11State::NoServer, "no X server found"),
    ] {
        let mut session = start(&environment, None, x11);
        let (link, seen) = link(&mut session);
        assert_eq!(link.x11, state);
        assert!(seen.contains(said), "{seen:?}");
    }
}
