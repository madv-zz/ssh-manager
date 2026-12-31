//! The VNC tab: the application's own session against a made-up VNC server on
//! this computer, directly and through a real OpenSSH server (Linux only).
#![cfg(feature = "vnc")]

#[cfg(target_os = "linux")]
#[path = "../../ssh/tests/support/mod.rs"]
mod support;

use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, OutputCommand, PointerButton, Pos2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use ssh_manager::cli::{Target, destination_of};
use ssh_manager::imported::SavedHost;
use ssh_manager::resolve::{Environment, excepted, plan};
use ssh_manager::session::Session;
use ssh_manager::sidebar::HostEntry;
use ssh_manager::storage::{Exception, Storage};
use ssh_manager::vnc_address::{self, Address};
use ssh_manager::workspace::Workspace;

const WIDTH: u16 = 600;
const HEIGHT: u16 = 40;
const CONTROL: u32 = 0xffe3;
/// Control as the window library reports it outside macOS.
const CTRL: Modifiers = Modifiers {
    ctrl: true,
    command: true,
    ..Modifiers::NONE
};

/// What the client sent after logging in.
#[derive(Debug, PartialEq)]
enum Sent {
    Request { incremental: bool },
    Key(u32, bool),
    Pointer(u8, u16, u16),
    Clipboard(String),
    Password([u8; 16]),
    Gone,
}

struct Desktop {
    port: u16,
    sent: Receiver<Sent>,
    /// Bytes for the server to send.
    say: std::sync::mpsc::Sender<Vec<u8>>,
    /// One for every connection that was made.
    connected: Receiver<()>,
}

fn take(stream: &mut TcpStream, length: usize) -> std::io::Result<Vec<u8>> {
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from(u16_at(bytes, at)) << 16 | u32::from(u16_at(bytes, at + 2))
}

/// One connection of an RFB 3.8 server that offers `security`.
fn serve(
    mut stream: TcpStream,
    security: u8,
    sent: &std::sync::mpsc::Sender<Sent>,
    say: &std::sync::Arc<std::sync::Mutex<Option<TcpStream>>>,
) -> std::io::Result<()> {
    stream.write_all(b"RFB 003.008\n")?;
    take(&mut stream, 12)?;
    stream.write_all(&[1, security])?;
    take(&mut stream, 1)?;
    if security == 2 {
        stream.write_all(&[7; 16])?;
        let answer = take(&mut stream, 16)?;
        let _ = sent.send(Sent::Password(answer.try_into().expect("16 bytes")));
    }
    stream.write_all(&[0; 4])?;
    take(&mut stream, 1)?;
    let mut hello = Vec::new();
    hello.extend(WIDTH.to_be_bytes());
    hello.extend(HEIGHT.to_be_bytes());
    hello.extend([0; 16]);
    hello.extend(4_u32.to_be_bytes());
    hello.extend(b"test");
    stream.write_all(&hello)?;
    // Pixel format and encodings.
    take(&mut stream, 20 + 16)?;
    *say.lock().expect("lock") = Some(stream.try_clone()?);
    let mut pictured = false;
    loop {
        let message = match take(&mut stream, 1)?[0] {
            3 => {
                let rest = take(&mut stream, 9)?;
                if !pictured {
                    pictured = true;
                    let mut update = vec![0, 0, 0, 1, 0, 0, 0, 0];
                    update.extend(WIDTH.to_be_bytes());
                    update.extend(HEIGHT.to_be_bytes());
                    update.extend([0; 4]);
                    update.resize(
                        update.len() + usize::from(WIDTH) * usize::from(HEIGHT) * 4,
                        99,
                    );
                    stream.write_all(&update)?;
                }
                Sent::Request {
                    incremental: rest[0] != 0,
                }
            }
            4 => {
                let rest = take(&mut stream, 7)?;
                Sent::Key(u32_at(&rest, 3), rest[0] != 0)
            }
            5 => {
                let rest = take(&mut stream, 5)?;
                Sent::Pointer(rest[0], u16_at(&rest, 1), u16_at(&rest, 3))
            }
            6 => {
                let rest = take(&mut stream, 7)?;
                let text = take(&mut stream, u32_at(&rest, 3) as usize)?;
                Sent::Clipboard(text.into_iter().map(char::from).collect())
            }
            _ => return Ok(()),
        };
        let _ = sent.send(message);
    }
}

/// A server that asks for `security`: 1 nothing, 2 a password.
fn desktop(security: u8) -> Desktop {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("address").port();
    let (report, sent) = channel();
    let (say, to_say) = channel::<Vec<u8>>();
    let (made, connected) = channel();
    let stream = std::sync::Arc::new(std::sync::Mutex::new(None::<TcpStream>));
    let writer = stream.clone();
    std::thread::spawn(move || {
        for bytes in to_say {
            if let Some(stream) = writer.lock().expect("lock").as_mut() {
                let _ = stream.write_all(&bytes);
            }
        }
    });
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            let _ = made.send(());
            let (report, stream) = (report.clone(), stream.clone());
            std::thread::spawn(move || {
                let _ = serve(incoming, security, &report, &stream);
                let _ = report.send(Sent::Gone);
            });
        }
    });
    Desktop {
        port,
        sent,
        say,
        connected,
    }
}

fn environment(exceptions: Vec<Exception>) -> Environment {
    Environment {
        home: std::env::temp_dir().join("no-such-home"),
        local_user: "tester".to_owned(),
        agent: None,
        language: ssh_manager::prefs::Language::English,
        known_hosts: String::new(),
        keys: Vec::new(),
        passwords: Vec::new(),
        // The direct connections of these tests are allowed.
        exceptions: vec![exception("127.0.0.1")],
        vnc_exceptions: exceptions,
        profiles: Vec::new(),
        shown: Default::default(),
        read_ssh_config: true,
    }
}

fn harness(environment: Environment) -> Harness<'static, Workspace> {
    let workspace = Workspace::new(Box::new(move |target, _| {
        Session::start(target.clone(), environment.clone(), (80, 24), || {})
    }));
    Harness::builder()
        .with_size(vec2(1100.0, 700.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace)
}

/// Draw frames until `done`; the answers come from other threads.
fn until(
    harness: &mut Harness<'_, Workspace>,
    what: &str,
    mut done: impl FnMut(&Harness<'_, Workspace>) -> bool,
) {
    let started = Instant::now();
    loop {
        harness.step();
        if done(harness) {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(20), "no {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
    harness.step();
}

fn click(harness: &mut Harness<'_, Workspace>, label: &str) {
    until(harness, label, |h| h.query_by_label(label).is_some());
    harness.get_by_label(label).click();
    harness.step();
}

fn shows(harness: &mut Harness<'_, Workspace>, part: &str) {
    until(harness, part, |h| {
        h.query_all_by_label_contains(part).next().is_some()
    });
}

/// Everything the server received, after giving it time to arrive.
fn received(harness: &mut Harness<'_, Workspace>, desktop: &Desktop) -> Vec<Sent> {
    for _ in 0..20 {
        harness.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    desktop
        .sent
        .try_iter()
        .filter(|s| !matches!(s, Sent::Request { .. }))
        .collect()
}

fn direct(port: u16) -> Target {
    destination_of(&format!("vnc+direct://127.0.0.1:{port}")).expect("target")
}

/// Open a direct connection, agree to it and wait for the picture.
fn connected(desktop: &Desktop) -> Harness<'static, Workspace> {
    let mut harness = harness(environment(Vec::new()));
    harness.state_mut().open(direct(desktop.port), "");
    click(&mut harness, "Connect unencrypted");
    pictured(&mut harness);
    harness
}

fn pictured(harness: &mut Harness<'_, Workspace>) {
    until(harness, "picture", |h| {
        h.state().tabs[0]
            .view
            .vnc
            .as_ref()
            .is_some_and(|v| v.area().is_some())
    });
}

fn area(harness: &Harness<'_, Workspace>) -> egui::Rect {
    let vnc = harness.state().tabs[0].view.vnc.as_ref().expect("pane");
    vnc.area().expect("area")
}

fn button(harness: &mut Harness<'_, Workspace>, pos: Pos2, button: PointerButton, pressed: bool) {
    harness.event(Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    });
    harness.step();
}

fn key(harness: &mut Harness<'_, Workspace>, key: Key, pressed: bool, modifiers: Modifiers) {
    harness.input_mut().modifiers = modifiers;
    harness.event(Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    });
    harness.step();
}

fn clipboard(text: &str) -> Vec<u8> {
    let mut message = vec![3, 0, 0, 0];
    message.extend(u32::try_from(text.len()).expect("short").to_be_bytes());
    message.extend(text.as_bytes());
    message
}

#[test]
fn a_vnc_destination_is_read() {
    let tunnel = |host: &str, port| Address {
        direct: false,
        host: host.to_owned(),
        port,
    };
    assert_eq!(vnc_address::parse("vnc://box"), Some(tunnel("box", 5900)));
    assert_eq!(
        vnc_address::parse("vnc://box:5901/"),
        Some(tunnel("box", 5901))
    );
    assert_eq!(vnc_address::parse("vnc://[::1]:7"), Some(tunnel("::1", 7)));
    assert_eq!(
        vnc_address::parse("vnc://fe80::1"),
        Some(tunnel("fe80::1", 5900))
    );
    assert!(
        vnc_address::parse("vnc+direct://box")
            .expect("direct")
            .direct
    );
    for wrong in ["box", "vnc://", "vnc://-x", "vnc://box:0", "vnc://box:no"] {
        assert_eq!(vnc_address::parse(wrong), None, "{wrong}");
    }
    // The user is that of SSH, however it is written.
    for written in ["vnc://me@box", "me@vnc://box"] {
        let target = destination_of(written).expect("target");
        assert_eq!(target.host, "vnc://box", "{written}");
        assert_eq!(target.user.as_deref(), Some("me"), "{written}");
    }
    // Read as rdp:// is: any case, and no password in the address.
    let target = destination_of("VNC://me@box").expect("target");
    assert_eq!(target.host, "vnc://box");
    for wrong in [
        "vnc://a:made-up@box",
        "a@vnc://b@box",
        "vnc://@box",
        "vnc://me@-x",
    ] {
        assert_eq!(destination_of(wrong), None, "{wrong}");
    }
}

/// Nothing goes outside SSH before the user agreed, and it stays visible.
#[test]
fn an_unencrypted_connection_is_asked_and_marked() {
    let desktop = desktop(1);
    let mut harness = harness(environment(Vec::new()));
    harness.state_mut().open(direct(desktop.port), "");
    shows(&mut harness, "Connect without encryption?");
    // Enter does not agree.
    harness.key_press(Key::Enter);
    harness.run_steps(5);
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        desktop.connected.try_recv().is_err(),
        "nothing was asked for"
    );
    click(&mut harness, "Connect unencrypted");
    pictured(&mut harness);
    shows(&mut harness, "NOT ENCRYPTED");
    let vnc = harness.state().tabs[0].view.vnc.as_ref().expect("pane");
    assert_eq!(vnc.screen_size(), (usize::from(WIDTH), usize::from(HEIGHT)));
    // The next picture is asked for as changes only.
    until(&mut harness, "request", |_| {
        desktop
            .sent
            .try_iter()
            .any(|s| s == Sent::Request { incremental: true })
    });
}

/// #281: without an exception nothing is asked and nothing is connected.
#[test]
fn an_unencrypted_connection_needs_an_exception() {
    let desktop = desktop(1);
    let mut environment = environment(Vec::new());
    environment.exceptions = Vec::new();
    let mut harness = harness(environment);
    harness.state_mut().open(direct(desktop.port), "");
    shows(&mut harness, "only works with an exception");
    assert!(harness.query_by_label("Connect unencrypted").is_none());
    assert!(desktop.connected.try_recv().is_err());
}

#[test]
fn refusing_the_unencrypted_connection_connects_nowhere() {
    let desktop = desktop(1);
    let mut harness = harness(environment(Vec::new()));
    harness.state_mut().open(direct(desktop.port), "");
    click(&mut harness, "Do not connect");
    shows(&mut harness, "Not connected.");
    assert!(desktop.connected.try_recv().is_err());
}

#[test]
fn mouse_and_keys_reach_the_server() {
    let desktop = desktop(1);
    let mut harness = connected(&desktop);
    received(&mut harness, &desktop);
    let area = area(&harness);
    assert_eq!(area.size(), vec2(f32::from(WIDTH), f32::from(HEIGHT)));
    let at = area.min + vec2(10.0, 20.0);
    harness.event(Event::PointerMoved(at));
    harness.step();
    button(&mut harness, at, PointerButton::Primary, true);
    button(&mut harness, at, PointerButton::Primary, false);
    button(&mut harness, at, PointerButton::Secondary, true);
    button(&mut harness, at, PointerButton::Secondary, false);
    // A press beside the picture is not the server's.
    let beside = pos2(area.center().x, area.max.y + 50.0);
    button(&mut harness, beside, PointerButton::Primary, true);
    button(&mut harness, beside, PointerButton::Primary, false);
    assert_eq!(
        received(&mut harness, &desktop),
        [
            Sent::Pointer(0, 10, 20),
            Sent::Pointer(1, 10, 20),
            Sent::Pointer(0, 10, 20),
            Sent::Pointer(4, 10, 20),
            Sent::Pointer(0, 10, 20),
        ]
    );

    harness.event(Event::Text("a".into()));
    harness.step();
    key(&mut harness, Key::Enter, true, Modifiers::NONE);
    key(&mut harness, Key::Enter, false, Modifiers::NONE);
    key(&mut harness, Key::A, true, CTRL);
    key(&mut harness, Key::A, false, CTRL);
    // The window library makes this of Control+C.
    harness.event(Event::Copy);
    harness.step();
    harness.input_mut().modifiers = Modifiers::NONE;
    harness.step();
    let down_up = |k| [Sent::Key(k, true), Sent::Key(k, false)];
    let mut wanted = Vec::new();
    wanted.extend(down_up(u32::from('a')));
    wanted.extend(down_up(0xff0d));
    wanted.push(Sent::Key(CONTROL, true));
    wanted.extend(down_up(u32::from('a')));
    wanted.extend(down_up(u32::from('c')));
    wanted.push(Sent::Key(CONTROL, false));
    assert_eq!(received(&mut harness, &desktop), wanted);
}

/// A dialog, another tab and a locked vault get no input to the server, and
/// what was held is let go.
#[test]
fn no_input_while_something_else_is_in_front() {
    let desktop = desktop(1);
    let mut harness = connected(&desktop);
    received(&mut harness, &desktop);
    let held = |harness: &mut Harness<'_, Workspace>| {
        key(harness, Key::A, true, CTRL);
        assert_eq!(
            received(harness, &desktop),
            [Sent::Key(CONTROL, true), Sent::Key(u32::from('a'), true)]
        );
    };
    let released = [Sent::Key(u32::from('a'), false), Sent::Key(CONTROL, false)];
    let input = |harness: &mut Harness<'_, Workspace>| {
        harness.input_mut().modifiers = Modifiers::NONE;
        let at = pos2(600.0, 350.0);
        harness.event(Event::Text("z".into()));
        harness.step();
        button(harness, at, PointerButton::Primary, true);
        button(harness, at, PointerButton::Primary, false);
    };

    held(&mut harness);
    harness.state_mut().keys.open = true;
    input(&mut harness);
    assert_eq!(received(&mut harness, &desktop), released, "dialog");
    harness.state_mut().keys.open = false;
    harness.run_steps(3);
    received(&mut harness, &desktop);

    held(&mut harness);
    harness.state_mut().add(ssh_manager::workspace::Tab {
        title: "other".to_owned(),
        target: None,
        production: false,
        view: ssh_manager::window::View::default(),
    });
    input(&mut harness);
    assert_eq!(received(&mut harness, &desktop), released, "other tab");
    harness.state_mut().close(1);
    harness.run_steps(3);
    received(&mut harness, &desktop);

    held(&mut harness);
    let directory = std::env::temp_dir().join(format!("vnc-lock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    let secret = format!("{:?}", &vault::new_key_file().expect("random")[..16]);
    harness.state_mut().storage = Some(Storage::create(&directory, &secret).expect("vault"));
    harness.state_mut().lock();
    input(&mut harness);
    assert_eq!(received(&mut harness, &desktop), released, "locked");
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn closing_the_tab_ends_the_connection() {
    let desktop = desktop(1);
    let mut harness = connected(&desktop);
    received(&mut harness, &desktop);
    harness.state_mut().close(0);
    until(&mut harness, "end", |_| {
        desktop.sent.try_iter().any(|s| s == Sent::Gone)
    });
}

/// The clipboard only crosses on a click, in either direction.
#[test]
fn the_clipboard_waits_for_a_click() {
    let desktop = desktop(1);
    let mut harness = connected(&desktop);
    received(&mut harness, &desktop);
    let copied = |harness: &Harness<'_, Workspace>| -> Vec<String> {
        let commands = &harness.output().platform_output.commands;
        commands
            .iter()
            .filter_map(|c| match c {
                OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            })
            .collect()
    };

    desktop.say.send(clipboard("from there")).expect("say");
    until(&mut harness, "offer", |h| {
        assert_eq!(copied(h), Vec::<String>::new(), "not asked for");
        h.query_by_label("The server offers text.").is_some()
    });
    harness.get_by_label("Copy the server's clipboard").click();
    let mut taken = Vec::new();
    for _ in 0..4 {
        harness.step();
        taken.extend(copied(&harness));
    }
    assert_eq!(taken, ["from there"]);

    // A paste that no button asked for is a key combination and nothing more.
    received(&mut harness, &desktop);
    harness.event(Event::Paste("private".into()));
    let sent = received(&mut harness, &desktop);
    assert!(sent.contains(&Sent::Key(u32::from('v'), true)), "{sent:?}");
    assert!(
        !sent.iter().any(|s| matches!(s, Sent::Clipboard(_))),
        "{sent:?}"
    );

    click(&mut harness, "Send my clipboard");
    harness.event(Event::Paste("from here".into()));
    assert_eq!(
        received(&mut harness, &desktop),
        [Sent::Clipboard("from here".to_owned())]
    );
}

fn exception(hosts: &str) -> Exception {
    Exception {
        hosts: hosts.to_owned(),
        reason: "old desktop".to_owned(),
        until: "2999-01-01".to_owned(),
        ..Default::default()
    }
}

#[test]
fn a_vnc_password_needs_an_exception() {
    let desktop = desktop(2);
    // One for old SSH algorithms is not one for the VNC password.
    let mut environment = environment(Vec::new());
    environment.exceptions = vec![exception("127.0.0.1")];
    environment.vnc_exceptions.clear();
    let mut harness = harness(environment);
    harness.state_mut().open(direct(desktop.port), "");
    click(&mut harness, "Connect unencrypted");
    shows(&mut harness, "only works with a VNC password exception");
    assert!(harness.query_by_label("Log in").is_none());
    assert!(
        !desktop
            .sent
            .try_iter()
            .any(|s| matches!(s, Sent::Password(_)))
    );
}

#[test]
fn a_vnc_password_is_typed_and_the_weakness_shown() {
    let desktop = desktop(2);
    let mut harness = harness(environment(vec![exception("127.0.0.1")]));
    harness.state_mut().open(direct(desktop.port), "");
    click(&mut harness, "Connect unencrypted");
    shows(&mut harness, "asks for a password");
    shows(&mut harness, "DES");
    assert!(harness.query_by_label("Remember in the vault").is_none());
    let secret = format!("{:?}", &vault::new_key_file().expect("random")[..2]);
    harness.event(Event::Text(secret));
    harness.step();
    click(&mut harness, "Log in");
    pictured(&mut harness);
    shows(&mut harness, "DES");
    until(&mut harness, "answer", |_| {
        desktop
            .sent
            .try_iter()
            .any(|s| matches!(s, Sent::Password(_)))
    });
}

/// Also from quick connect, which gives no tag.
#[test]
fn production_stays_marked() {
    let mut workspace = Workspace::new(Box::new(|_, _| unreachable!("no session")));
    // Without this a session would start.
    workspace.gate = Some(ssh_manager::gate::Gate::new(std::env::temp_dir()));
    workspace.sidebar.hosts = vec![HostEntry {
        name: "core".to_owned(),
        address: "192.0.2.1".to_owned(),
        tag: "vrp-prod".to_owned(),
        ..HostEntry::default()
    }];
    workspace.sidebar.hosts.push(HostEntry {
        name: "Six.example.com.".to_owned(),
        address: "2001:db8::1".to_owned(),
        tag: "prod".to_owned(),
        ..HostEntry::default()
    });
    for written in [
        "vnc://core",
        "vnc+direct://192.0.2.1:5901",
        "vnc://[2001:DB8:0::1]:5901",
        "vnc://six.example.com",
    ] {
        workspace.open(destination_of(written).expect("target"), "");
        assert!(workspace.tabs.last().expect("tab").production, "{written}");
    }
    workspace.open(destination_of("vnc://other").expect("target"), "");
    assert!(!workspace.tabs.last().expect("tab").production);
}

/// The normal way: through SSH, with nothing to agree to.
#[cfg(target_os = "linux")]
mod tunnel {
    use super::*;

    use super::support;

    #[test]
    fn the_picture_comes_through_ssh() {
        let server = support::Server::start("", ("ed25519", 0));
        server.user_key("ed25519", 0);
        let desktop = desktop(1);
        let home = server.dir.join("home");
        std::fs::create_dir_all(home.join(".ssh")).expect("directory");
        let config = format!(
            "Host box\n HostName 127.0.0.1\n Port {}\n IdentityFile {}\n",
            server.port,
            server.dir.join("user-ed25519-0").display()
        );
        std::fs::write(home.join(".ssh/config"), config).expect("config");
        let key = std::fs::read_to_string(server.dir.join("host.pub")).expect("key");
        let known = format!("[127.0.0.1]:{} {key}", server.port);
        std::fs::write(home.join(".ssh/known_hosts"), known).expect("known_hosts");
        let mut environment = environment(Vec::new());
        environment.home = home;
        environment.local_user = support::user();
        let mut harness = harness(environment);
        let target = destination_of(&format!("vnc://box:{}", desktop.port)).expect("target");
        harness.state_mut().open(target, "");
        pictured(&mut harness);
        assert!(harness.query_by_label("VNC through SSH.").is_some());
        assert!(
            harness
                .query_all_by_label_contains("NOT ENCRYPTED")
                .next()
                .is_none()
        );
        assert!(server.log().contains("direct-tcpip"), "{}", server.log());
        harness.state_mut().close(0);
        until(&mut harness, "end", |_| {
            desktop.sent.try_iter().any(|s| s == Sent::Gone)
        });
    }
}

/// A listed host offers its screen on the right mouse button, through SSH.
#[test]
fn a_listed_host_opens_its_screen_from_the_list() {
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = opened.clone();
    let mut workspace = Workspace::new(Box::new(move |target: &Target, _| {
        seen.borrow_mut().push(target.host.clone());
        let (_, events) = tokio::sync::mpsc::channel(1);
        let (input, _) = tokio::sync::mpsc::unbounded_channel();
        let (size, _) = tokio::sync::watch::channel((80, 24));
        Session {
            events,
            input,
            size,
            breaks: None,
            files: None,
        }
    }));
    workspace.sidebar.hosts = vec![HostEntry {
        name: "desk".to_owned(),
        address: "desk.example.com".to_owned(),
        ..HostEntry::default()
    }];
    let mut harness = Harness::builder()
        .with_size(vec2(900.0, 500.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    harness.run();
    harness.get_by_label("desk").click_secondary();
    harness.run();
    harness.get_by_label("VNC screen (through SSH)").click();
    harness.run();
    assert_eq!(*opened.borrow(), ["vnc://desk"]);
}

/// The port of an imported host is that of its SSH server: without it the
/// stored password would go to whatever listens on port 22.
#[test]
fn an_imported_host_keeps_its_ssh_port() {
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = opened.clone();
    let mut workspace = Workspace::new(Box::new(move |target: &Target, _| {
        seen.borrow_mut().push(target.clone());
        let (_, events) = tokio::sync::mpsc::channel(1);
        let (input, _) = tokio::sync::mpsc::unbounded_channel();
        let (size, _) = tokio::sync::watch::channel((80, 24));
        Session {
            events,
            input,
            size,
            breaks: None,
            files: None,
        }
    }));
    workspace.sidebar.set_imported(&[SavedHost {
        name: "lab".to_owned(),
        address: "192.0.2.7".to_owned(),
        user: Some("me".to_owned()),
        port: Some(2222),
        ..SavedHost::default()
    }]);
    let mut harness = Harness::builder()
        .with_size(vec2(900.0, 500.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    harness.run();
    harness.get_by_label("lab").click_secondary();
    harness.run();
    harness.get_by_label("VNC screen (through SSH)").click();
    harness.run();
    let opened = opened.borrow();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].host, "vnc://192.0.2.7");
    assert_eq!(opened[0].user.as_deref(), Some("me"));
    assert_eq!(opened[0].port, Some(2222));
}

/// Allowing a VNC password allows nothing else.
#[test]
fn a_vnc_exception_leaves_ssh_and_telnet_strict() {
    let environment = environment(vec![exception("box")]);
    let target = destination_of("box").expect("target");
    let plan = plan(&target, &environment, &HashSet::new()).expect("plan");
    let security = &plan.hops[0].security;
    assert!(matches!(security.policy, ssh::Policy::Strict));
    assert!(security.allow_old.is_empty());
    assert!(!excepted(&environment, "box", ""));
}

/// What is added under VNC in the vault is stored and passed on as that.
#[test]
fn a_vnc_exception_is_added_in_the_vault_apart_from_the_others() {
    let directory = std::env::temp_dir().join(format!("vnc-except-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    let secret = format!("{:?}", &vault::new_key_file().expect("random")[..16]);
    let passed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = passed.clone();
    let mut workspace = Workspace::new(Box::new(move |_, extras| {
        seen.borrow_mut()
            .push((extras.exceptions.len(), extras.vnc_exceptions));
        let (_, events) = tokio::sync::mpsc::channel(1);
        let (input, _) = tokio::sync::mpsc::unbounded_channel();
        let (size, _) = tokio::sync::watch::channel((80, 24));
        Session {
            events,
            input,
            size,
            breaks: None,
            files: None,
        }
    }));
    workspace.storage = Some(Storage::create(&directory, &secret).expect("vault"));
    workspace.keys.open = true;
    let mut harness = Harness::builder()
        .with_size(vec2(900.0, 700.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    harness.run();
    harness
        .get_all_by_label_contains("Exceptions for VNC passwords")
        .find(|node| node.accesskit_node().role() == Role::TextInput)
        .expect("hosts field")
        .focus();
    harness.run();
    for (at, text) in ["box", "old desktop", "2999-01-01"].into_iter().enumerate() {
        if at > 0 {
            harness.key_press(Key::Tab);
            harness.run();
        }
        harness.event(Event::Text(text.to_owned()));
        harness.run();
    }
    harness
        .get_all_by_label("Add")
        .last()
        .expect("button")
        .focus();
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();

    let data = &harness.state().storage.as_ref().expect("vault").data;
    assert!(data.exceptions.is_empty(), "{:?}", data.exceptions);
    assert_eq!(data.vnc_exceptions, [exception("box")]);
    harness
        .state_mut()
        .open(destination_of("box").expect("target"), "");
    assert_eq!(*passed.borrow(), [(0, vec![exception("box")])]);
    let _ = std::fs::remove_dir_all(&directory);
}

/// Locking lets go of what is held, and Wipe all ends the tab. A VNC tab takes
/// no part in sending to several.
#[test]
fn lock_and_wipe_let_go_of_a_vnc_tab() {
    let desktop = desktop(1);
    let mut harness = connected(&desktop);
    let directory = std::env::temp_dir().join(format!("vnc-wipe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    let secret = format!("{:?}", &vault::new_key_file().expect("random")[..16]);
    let storage = Storage::create(&directory, &secret).expect("vault");
    storage.save(Default::default()).expect("save");
    harness.state_mut().storage = Some(storage);
    harness.state_mut().open(direct(desktop.port), "");
    harness.run_steps(3);
    assert!(
        harness
            .query_all_by_label_contains("Send to vnc")
            .next()
            .is_none()
    );
    harness.state_mut().close(1);
    harness.run_steps(3);
    key(&mut harness, Key::Enter, true, Modifiers::NONE);
    received(&mut harness, &desktop);
    harness.state_mut().lock();
    assert!(received(&mut harness, &desktop).contains(&Sent::Key(0xff0d, false)));

    harness.state_mut().wipe.directory = Some(directory.clone());
    harness.state_mut().wipe.open = true;
    harness.state_mut().wipe.typed = ssh_manager::lang::ENGLISH.wipe_phrase.to_owned();
    harness.run_steps(3);
    click(&mut harness, "Destroy now");
    assert!(harness.state().tabs.is_empty());
    assert!(!directory.join("vault").exists());
    until(&mut harness, "the hang up", |_| {
        desktop.sent.try_iter().any(|s| s == Sent::Gone)
    });
    let _ = std::fs::remove_dir_all(&directory);
}
