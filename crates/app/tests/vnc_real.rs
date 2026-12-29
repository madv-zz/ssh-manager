//! The VNC tab against a real server (TigerVNC with an xterm), through an SSH
//! tunnel and directly. Run by `dev/vnc-real.sh`.
#![cfg(all(feature = "vnc", target_os = "linux"))]

#[path = "../../ssh/tests/support/mod.rs"]
mod support;

use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use egui::{Event, Key, Modifiers, PointerButton, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::cli::destination_of;
use ssh_manager::prefs::Language;
use ssh_manager::resolve::Environment;
use ssh_manager::session::Session;
use ssh_manager::storage::Exception;
use ssh_manager::workspace::Workspace;
use support::{Server, user};

struct Running(Vec<Child>);

impl Drop for Running {
    fn drop(&mut self) {
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(30), "no {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A desktop without a password, listening on this computer only.
fn desktop(display: u32) -> (u16, Running) {
    let port = TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("address")
        .port();
    let name = format!(":{display}");
    let server = Command::new("Xvnc")
        .args([name.as_str(), "-localhost", "-SecurityTypes", "None"])
        .args(["-geometry", "600x400", "-rfbport", &port.to_string()])
        .spawn()
        .expect("Xvnc");
    let mut running = Running(vec![server]);
    wait("VNC server", || {
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    let terminal = Command::new("xterm")
        .args(["-geometry", "99x30+0+0", "-e", "sh"])
        .env("DISPLAY", &name)
        .spawn()
        .expect("xterm");
    running.0.push(terminal);
    std::thread::sleep(Duration::from_secs(2));
    (port, running)
}

/// Connect, click the picture and type a command that leaves `marker`.
fn type_into(environment: Environment, destination: &str, direct: bool, marker: &Path) {
    let workspace = Workspace::new(Box::new(move |target, _| {
        Session::start(target.clone(), environment.clone(), (80, 24), || {})
    }));
    let mut harness = Harness::builder()
        .with_size(vec2(1100.0, 700.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    let target = destination_of(destination).expect("target");
    harness.state_mut().open(target, "");
    if direct {
        wait("question", || {
            harness.step();
            harness.query_by_label("Connect unencrypted").is_some()
        });
        // The window is only placed after its first frame.
        harness.step();
        harness.get_by_label("Connect unencrypted").click();
    }
    let area = |h: &Harness<'_, Workspace>| h.state().tabs[0].view.vnc.as_ref()?.area();
    let started = Instant::now();
    while area(&harness).is_none() {
        harness.step();
        if started.elapsed() > Duration::from_secs(20) {
            for node in harness.query_all_by_label_contains(" ") {
                eprintln!("shown: {node:?}");
            }
            panic!("no picture");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let pos = area(&harness).expect("area").left_top() + vec2(100.0, 100.0);
    harness.event(Event::PointerMoved(pos));
    for pressed in [true, false] {
        harness.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        harness.step();
    }
    harness.event(Event::Text(format!("touch {}", marker.display())));
    harness.step();
    for pressed in [true, false] {
        harness.event(Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        harness.step();
    }
    wait("file made on the desktop", || {
        harness.step();
        marker.exists()
    });
}

fn environment(home: &Path) -> Environment {
    Environment {
        home: home.to_owned(),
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

#[test]
#[ignore = "needs Xvnc and xterm: dev/vnc-real.sh"]
fn through_ssh_to_a_real_desktop() {
    let server = Server::start("", ("ed25519", 0));
    server.user_key("ed25519", 0);
    let home = server.dir.join("home");
    std::fs::create_dir_all(home.join(".ssh")).expect("home");
    let config = format!(
        "Host box\n HostName 127.0.0.1\n Port {}\n IdentityFile {}\n",
        server.port,
        server.dir.join("user-ed25519-0").display()
    );
    std::fs::write(home.join(".ssh/config"), config).expect("config");
    let key = std::fs::read_to_string(server.dir.join("host.pub")).expect("key");
    let known = format!("[127.0.0.1]:{} {key}", server.port);
    std::fs::write(home.join(".ssh/known_hosts"), known).expect("known_hosts");

    let (port, _desktop) = desktop(71);
    let marker = server.dir.join("typed-through-ssh");
    type_into(
        environment(&home),
        &format!("vnc://box:{port}"),
        false,
        &marker,
    );
}

#[test]
#[ignore = "needs Xvnc and xterm: dev/vnc-real.sh"]
fn directly_to_a_real_desktop() {
    let (port, _desktop) = desktop(72);
    let dir = std::env::temp_dir().join(format!("vnc-real-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("directory");
    let mut environment = environment(&dir);
    environment.exceptions = vec![Exception {
        hosts: "127.0.0.1".to_owned(),
        reason: "test".to_owned(),
        until: "2999-01-01".to_owned(),
        ..Exception::default()
    }];
    let marker = dir.join("typed-directly");
    type_into(
        environment,
        &format!("vnc+direct://127.0.0.1:{port}"),
        true,
        &marker,
    );
    let _ = std::fs::remove_dir_all(dir);
}
