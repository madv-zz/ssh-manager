//! Remote Desktop tabs against the small server of the RDP crate, on this
//! computer only.
#![cfg(feature = "rdp")]

#[path = "../../rdp/tests/support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::accesskit::Role;
use egui::epaint::Primitive;
use egui::{Event, Key, Modifiers, OutputCommand, PointerButton, TextureId, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use ironrdp::pdu::input::fast_path::FastPathInputEvent;
use rdp::Fingerprint;
use ssh_manager::cli::{Target, destination_of};
use ssh_manager::session::Session;
use ssh_manager::sidebar::HostEntry;
use ssh_manager::storage::{Certificate, Data, Exception, Storage, StoredPassword};
use ssh_manager::workspace::Workspace;

use support::{Command, Seen, Server};

/// The server on a thread of its own, for any number of connections.
struct Remote {
    port: u16,
    fingerprint: Fingerprint,
    password: String,
    seen: Arc<Mutex<Seen>>,
    received: Arc<Mutex<Vec<u8>>>,
    commands: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedSender<Command>>>>,
}

fn remote() -> Remote {
    let server = Server::new();
    let fingerprint = server.fingerprint();
    let password = server.password.as_str().to_owned();
    let seen = server.seen.clone();
    let received = server.recorded.0.clone();
    let commands = Arc::new(Mutex::new(None));
    let latest = commands.clone();
    let (port_out, port_in) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        tokio::task::LocalSet::new().block_on(&runtime, async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            port_out
                .send(listener.local_addr().unwrap().port())
                .unwrap();
            loop {
                let (tcp, _) = listener.accept().await.unwrap();
                let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
                *latest.lock().unwrap() = Some(sender);
                let server = server.clone();
                tokio::task::spawn_local(async move {
                    // A client that gives up is what some tests are about.
                    let _ = server.serve(tcp, receiver).await;
                });
            }
        });
    });
    Remote {
        port: port_in.recv().unwrap(),
        fingerprint,
        password,
        seen,
        received,
        commands,
    }
}

impl Remote {
    fn target(&self) -> Target {
        Target {
            host: format!("rdp://127.0.0.1:{}", self.port),
            user: Some(support::USER.to_owned()),
            ..Target::default()
        }
    }

    fn command(&self, command: Command) {
        self.commands
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(command)
            .unwrap();
    }

    fn inputs(&self) -> Vec<FastPathInputEvent> {
        self.seen.lock().unwrap().input.clone()
    }

    /// Everything the client sent inside TLS, over all connections.
    fn received(&self) -> usize {
        self.received.lock().unwrap().len()
    }
}

type Window = Harness<'static, Workspace>;

fn window() -> Window {
    let workspace = Workspace::new(Box::new(|target: &Target, _| {
        panic!("no SSH session for {}", target.host)
    }));
    Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace)
}

/// Removes the vault of a test. Its password is made for each run.
struct Vault(PathBuf);

impl Drop for Vault {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What the vault of the window holds.
fn data(window: &Window) -> &Data {
    &window.state().storage.as_ref().unwrap().data
}

/// A vault with the password of the server and, when asked, leave for NTLM.
fn vault(window: &mut Window, name: &str, remote: &Remote, ntlm: Option<&str>) -> Vault {
    let directory = std::env::temp_dir().join(format!("rdp-ui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    let secret = format!("{:?}", &vault::new_key_file().expect("random")[..16]);
    let mut storage = Storage::create(&directory, &secret).unwrap();
    storage.data.passwords.push(StoredPassword {
        port: None,
        hosts: "rdp://127.0.0.1".to_owned(),
        user: support::USER.to_owned(),
        password: remote.password.clone().into(),
    });
    if let Some(until) = ntlm {
        storage.data.ntlm.push(Exception {
            hosts: "127.0.0.1".to_owned(),
            reason: "local account".to_owned(),
            until: until.to_owned(),
            ..Default::default()
        });
    }
    window.state_mut().storage = Some(storage);
    Vault(directory)
}

/// Draw frames until `done`; the server answers on its own time.
fn until(window: &mut Window, what: &str, done: impl Fn(&Window) -> bool) {
    let start = Instant::now();
    loop {
        window.step();
        if done(window) {
            return;
        }
        if start.elapsed() > Duration::from_secs(20) {
            panic!("waited for {what}: {:?}", texts(window));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Wait until the server has changed the screen to a width that `ok` accepts.
/// Input that crosses such a change on its way is lost, so a test that changed
/// the size of a pane waits here before it types.
fn resized(window: &mut Window, remote: &Remote, what: &str, ok: impl Fn(u32) -> bool) {
    until(window, what, |_| {
        let seen = remote.seen.lock().unwrap();
        seen.sizes.last().is_some_and(|&(width, _)| ok(width))
    });
}

/// What is on screen, to say why a wait failed.
fn texts(window: &Window) -> Vec<String> {
    window
        .root()
        .children_recursive()
        .filter_map(|node| {
            let node = node.accesskit_node();
            node.label().or_else(|| node.value())
        })
        .collect()
}

fn shows(window: &Window, text: &str) -> bool {
    window.query_by_label_contains(text).is_some()
}

/// A dialog settles in place in its first frames.
fn click(window: &mut Window, label: &str) {
    window.run_steps(2);
    window.get_by_label(label).click();
    window.step();
}

fn connect(window: &mut Window) {
    window.step();
    window.get_by_label("Connect").click();
}

fn connected(window: &Window) -> bool {
    shows(window, "Clipboard: ")
}

/// Accept the certificate and wait for the picture.
fn trust(window: &mut Window) {
    until(window, "the certificate question", |w| {
        shows(w, "is not known")
    });
    click(window, "Trust this once");
    until(window, "the connection", connected);
    window.run_steps(3);
}

const UNTIL: &str = "2999-01-01";

#[test]
fn an_unknown_certificate_is_shown_and_refusing_sends_nothing() {
    let remote = remote();
    let mut window = window();
    let _vault = vault(&mut window, "unknown", &remote, Some(UNTIL));
    window.state_mut().open(remote.target(), "");
    connect(&mut window);
    until(&mut window, "the question", |w| shows(w, "is not known"));
    assert!(shows(&window, &remote.fingerprint.to_string()));
    assert_eq!(remote.received(), 0);
    // Enter does not accept.
    window.key_press(Key::Enter);
    window.run_steps(3);
    assert!(shows(&window, "is not known"));
    click(&mut window, "Do not connect");
    until(&mut window, "the end", |w| shows(w, "was not trusted"));
    assert_eq!(remote.received(), 0);
    assert!(data(&window).certificates.is_empty());
}

#[test]
fn a_remembered_certificate_is_not_asked_again() {
    let remote = remote();
    let mut window = window();
    let _vault = vault(&mut window, "remember", &remote, Some(UNTIL));
    window.state_mut().open(remote.target(), "");
    connect(&mut window);
    until(&mut window, "the question", |w| shows(w, "is not known"));
    click(&mut window, "Trust and remember");
    until(&mut window, "the connection", connected);
    let kept = data(&window).certificates.clone();
    assert_eq!(
        kept,
        [Certificate {
            host: format!("127.0.0.1:{}", remote.port),
            fingerprint: remote.fingerprint.to_string(),
        }]
    );
    window.state_mut().close(0);
    window.state_mut().open(remote.target(), "");
    connect(&mut window);
    until(&mut window, "the second connection", connected);
    assert!(!shows(&window, "is not known"));
}

/// As a changed SSH host key: no question. Only after the remembered one is
/// removed in the vault window is the new one asked about.
#[test]
fn a_changed_certificate_is_refused() {
    let remote = remote();
    let old = Server::new().fingerprint();
    let mut window = window();
    let _vault = vault(&mut window, "changed", &remote, Some(UNTIL));
    let storage = window.state_mut().storage.as_mut().unwrap();
    storage.data.certificates.push(Certificate {
        host: format!("127.0.0.1:{}", remote.port),
        fingerprint: old.to_string(),
    });
    window.state_mut().open(remote.target(), "");
    connect(&mut window);
    until(&mut window, "the refusal", |w| shows(w, "Press Enter"));
    assert!(shows(
        &window,
        "another certificate than the remembered one"
    ));
    assert!(shows(&window, &remote.fingerprint.to_string()));
    assert!(window.query_by_label("Trust this once").is_none());
    assert_eq!(remote.received(), 0);
    assert_eq!(data(&window).certificates[0].fingerprint, old.to_string());
}

#[test]
fn ntlm_is_only_used_with_an_exception_that_has_not_ended() {
    for (name, exception, allowed) in [
        ("none", None, false),
        ("ended", Some("2001-01-01"), false),
        ("valid", Some(UNTIL), true),
    ] {
        let remote = remote();
        let mut window = window();
        let _vault = vault(&mut window, name, &remote, exception);
        window.state_mut().open(remote.target(), "");
        window.step();
        assert_eq!(shows(&window, "NTLM allowed until"), allowed, "{name}");
        connect(&mut window);
        until(&mut window, "the question", |w| shows(w, "is not known"));
        click(&mut window, "Trust this once");
        if allowed {
            until(&mut window, "the connection", connected);
            let log = data(&window).log.clone();
            assert!(
                log.iter()
                    .any(|e| e.what.starts_with("NTLM allowed for rdp://"))
            );
        } else {
            until(&mut window, "the refusal", |w| {
                shows(w, "Kerberos login did not work")
            });
        }
        let received = remote.received.lock().unwrap().clone();
        let ntlm = received.windows(7).any(|w| w == b"NTLMSSP");
        assert_eq!(ntlm, allowed, "{name}");
    }
}

#[test]
fn shows_the_picture_and_sends_keys_and_mouse() {
    let remote = remote();
    let mut window = window();
    let _vault = vault(&mut window, "input", &remote, Some(UNTIL));
    window.state_mut().open(remote.target(), "");
    connect(&mut window);
    trust(&mut window);
    remote.command(Command::Paint);
    window.run_steps(5);

    window.key_press(Key::Enter);
    window.event(Event::Text("é".to_owned()));
    window.step();
    let spot = pos2(600.0, 400.0);
    window.event(Event::PointerMoved(spot));
    for pressed in [true, false] {
        window.event(Event::PointerButton {
            pos: spot,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        window.step();
    }
    until(&mut window, "the input", |_| {
        let inputs = remote.inputs();
        let key = |code| {
            inputs
                .iter()
                .any(|e| matches!(e, FastPathInputEvent::KeyboardEvent(_, c) if *c == code))
        };
        let typed = inputs
            .iter()
            .any(|e| matches!(e, FastPathInputEvent::UnicodeKeyboardEvent(_, 0xe9)));
        let mouse = inputs
            .iter()
            .filter(|e| matches!(e, FastPathInputEvent::MouseEvent(_)))
            .count();
        key(0x1c) && typed && mouse >= 3
    });
}

/// No key or click reaches the server while a dialog of the program or the
/// lock screen is up, and what was held is released.
#[test]
fn nothing_is_typed_behind_a_dialog_or_the_lock_screen() {
    let remote = remote();
    let mut window = window();
    let _vault = vault(&mut window, "blocked", &remote, Some(UNTIL));
    window.state_mut().open(remote.target(), "");
    connect(&mut window);
    trust(&mut window);
    window.event(Event::Key {
        key: Key::F5,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    until(&mut window, "the key", |_| remote.inputs().len() == 1);
    window.state_mut().keys.open = true;
    until(&mut window, "the release", |_| remote.inputs().len() == 2);
    window.key_press(Key::Enter);
    window.event(Event::Text("secret".to_owned()));
    window.run_steps(5);
    window.state_mut().keys.open = false;
    window.state_mut().lock();
    window.step();
    window.key_press(Key::Enter);
    window.event(Event::Text("secret".to_owned()));
    for _ in 0..30 {
        window.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(remote.inputs().len(), 2, "{:?}", remote.inputs());
    assert_eq!(window.state().tabs.len(), 1);
}

#[test]
fn closing_the_tab_hangs_up_and_enter_after_the_end_asks_to_log_in_again() {
    let remote = remote();
    let mut window = window();
    let _vault = vault(&mut window, "close", &remote, Some(UNTIL));
    window.state_mut().open(remote.target(), "");
    connect(&mut window);
    trust(&mut window);
    // The server goes away.
    *remote.commands.lock().unwrap() = None;
    until(&mut window, "the end", |w| shows(w, "Press Enter"));
    window.key_press(Key::Enter);
    window.run_steps(3);
    assert!(shows(&window, "Connect"));
    assert!(!shows(&window, "Press Enter"));
}

#[test]
fn the_clipboard_is_shared_only_when_ticked() {
    for share in [false, true] {
        let remote = remote();
        let mut window = window();
        let _vault = vault(&mut window, &format!("clip-{share}"), &remote, Some(UNTIL));
        window.state_mut().open(remote.target(), "");
        window.step();
        if share {
            window
                .get_by_role_and_label(Role::CheckBox, "Share the clipboard (text only)")
                .click();
            window.step();
        }
        connect(&mut window);
        trust(&mut window);
        // Without leave the server is not even offered the channel.
        let received = remote.received.lock().unwrap().clone();
        assert_eq!(received.windows(7).any(|w| w == b"cliprdr"), share);
        window.event(Event::Paste("from the client".to_owned()));
        until(&mut window, "the paste keys", |_| {
            remote.inputs().len() >= 2
        });
        if share {
            until(&mut window, "the text", |_| {
                remote.seen.lock().unwrap().pasted.is_some()
            });
            remote.command(Command::CopyOnServer);
            until(&mut window, "the copy", |w| {
                w.output()
                    .platform_output
                    .commands
                    .iter()
                    .any(|c| matches!(c, OutputCommand::CopyText(t) if t == "from the server"))
            });
        } else {
            for _ in 0..30 {
                window.step();
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(remote.seen.lock().unwrap().pasted.is_none());
            assert!(!remote.seen.lock().unwrap().offered);
        }
    }
}

#[test]
fn a_typed_password_is_stored_only_after_it_worked() {
    let remote = remote();
    let mut window = window();
    let _vault = vault(&mut window, "typed", &remote, Some(UNTIL));
    window
        .state_mut()
        .storage
        .as_mut()
        .unwrap()
        .data
        .passwords
        .clear();
    window.state_mut().open(remote.target(), "");
    // The password field has the keyboard.
    window.run_steps(2);
    window.event(Event::Text(remote.password.clone()));
    window.step();
    window
        .get_by_role_and_label(Role::CheckBox, "Remember in the vault")
        .click();
    window.step();
    connect(&mut window);
    until(&mut window, "the question", |w| shows(w, "is not known"));
    assert!(data(&window).passwords.is_empty());
    click(&mut window, "Trust this once");
    until(&mut window, "the connection", connected);
    until(&mut window, "the vault", |w| data(w).passwords.len() == 1);
    assert_eq!(data(&window).passwords[0].hosts, "rdp://127.0.0.1");
}

/// A host of the list that is production stays marked when typed as rdp://.
#[test]
fn a_production_host_stays_marked() {
    let mut window = window();
    window.state_mut().sidebar.hosts = vec![HostEntry {
        name: "win".to_owned(),
        address: "win.example.com".to_owned(),
        tag: "win-prod".to_owned(),
        ..HostEntry::default()
    }];
    let target = Target {
        host: "rdp://win.example.com:3390".to_owned(),
        ..Target::default()
    };
    window.state_mut().open(target, "");
    window.step();
    assert!(window.state().tabs[0].production);
    assert!(shows(&window, "PRODUCTION: rdp://win.example.com:3390"));
}

/// Drawn as the program does it, by the processor and with its cache: a
/// change of the remote picture has to reach the window.
#[test]
fn a_changed_picture_is_drawn_again() {
    let remote = remote();
    let mut window = window();
    let _vault = vault(&mut window, "drawn", &remote, Some(UNTIL));
    window.state_mut().open(remote.target(), "");
    connect(&mut window);
    until(&mut window, "the question", |w| shows(w, "is not known"));
    click(&mut window, "Trust this once");

    let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Rgba);
    let mut pixels = vec![[0u8; 4]; 1000 * 700];
    let mut frame = |window: &mut Window| {
        window.step();
        // Only the picture: the letters are not what is tested here.
        let font = TextureId::Managed(0);
        let mut textures = window.output().textures_delta.clone();
        textures.set.retain(|(id, _)| *id != font);
        textures.free.clear();
        let mut jobs = window.ctx.tessellate(window.output().shapes.clone(), 1.0);
        jobs.retain(|job| matches!(&job.primitive, Primitive::Mesh(m) if m.texture_id != font));
        pixels.fill([0; 4]);
        let mut buffer = BufferMutRef::new(&mut pixels, 1000, 700);
        renderer.render(&mut buffer, &jobs, &textures, 1.0);
        std::thread::sleep(Duration::from_millis(10));
        pixels.iter().filter(|p| **p == [255, 0, 0, 255]).count()
    };
    let start = Instant::now();
    while !connected(&window) {
        assert!(start.elapsed() < Duration::from_secs(20), "not connected");
        assert_eq!(frame(&mut window), 0);
    }
    for _ in 0..5 {
        assert_eq!(frame(&mut window), 0);
    }
    remote.command(Command::Paint);
    let start = Instant::now();
    // The block is 64 by 64.
    while frame(&mut window) < 60 * 60 {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the block is not drawn"
        );
    }
}

/// A larger window asks the server for a larger screen.
#[test]
fn the_screen_follows_the_window() {
    let remote = remote();
    let mut window = window();
    let _vault = vault(&mut window, "resize", &remote, Some(UNTIL));
    window.state_mut().open(remote.target(), "");
    connect(&mut window);
    trust(&mut window);
    window.set_size(egui::vec2(1500.0, 900.0));
    let spot = pos2(1450.0, 830.0);
    let start = Instant::now();
    let beyond = || {
        remote.inputs().iter().any(|e| {
            matches!(e, FastPathInputEvent::MouseEvent(m)
                if m.x_position > 1100 && m.y_position > 640)
        })
    };
    while !beyond() {
        assert!(start.elapsed() < Duration::from_secs(20), "the size stayed");
        window.event(Event::PointerMoved(spot));
        window.step();
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_remembered_certificate_can_be_removed() {
    let remote = remote();
    let mut window = window();
    let _vault = vault(&mut window, "removed", &remote, Some(UNTIL));
    let storage = window.state_mut().storage.as_mut().unwrap();
    storage.data.certificates.push(Certificate {
        host: "win.example.com:3389".to_owned(),
        fingerprint: remote.fingerprint.to_string(),
    });
    window.state_mut().keys.open = true;
    window.run_steps(5);
    // Further down than the window shows.
    window
        .get_by_label("Remembered Remote Desktop certificates")
        .scroll_to_me();
    window.run_steps(10);
    click(&mut window, "Remembered Remote Desktop certificates");
    window.run_steps(30);
    window.get_by_label("win.example.com:3389").scroll_to_me();
    window.run_steps(10);
    window.get_all_by_label("Delete").last().unwrap().click();
    window.run_steps(10);
    window.get_by_label("Really delete").click();
    until(&mut window, "the removal", |w| {
        data(w).certificates.is_empty()
    });
}

/// The same server written otherwise keeps its pin, also one stored in
/// another writing; a stored pin that cannot be read refuses.
#[test]
fn a_pin_counts_however_the_host_is_written() {
    let other = Server::new().fingerprint().to_string();
    for (name, stored_host, stored, typed, wanted) in [
        ("case", "LOCALHOST.", None, "localhost", "Clipboard: "),
        (
            "dot",
            "localhost.",
            Some(&other),
            "LocalHost",
            "another certificate",
        ),
        (
            "unreadable",
            "127.0.0.1",
            Some(&"SHA256:zz".to_owned()),
            "127.0.0.1",
            "cannot be read",
        ),
    ] {
        let remote = remote();
        let mut window = window();
        let _vault = vault(&mut window, name, &remote, Some(UNTIL));
        let storage = window.state_mut().storage.as_mut().unwrap();
        storage.data.certificates.push(Certificate {
            host: format!("{stored_host}:{}", remote.port),
            fingerprint: stored
                .cloned()
                .unwrap_or_else(|| remote.fingerprint.to_string()),
        });
        storage.data.passwords[0].hosts = "rdp://*".to_owned();
        storage.data.ntlm[0].hosts = "*".to_owned();
        let target = Target {
            host: format!("rdp://{typed}:{}", remote.port),
            ..remote.target()
        };
        window.state_mut().open(target, "");
        connect(&mut window);
        until(&mut window, wanted, |w| {
            shows(w, wanted) || shows(w, "is not known")
        });
        assert!(shows(&window, wanted), "{name}: {:?}", texts(&window));
    }
}

/// The user may stand in the address; it never turns into an SSH session.
#[test]
fn a_user_in_the_address_is_a_remote_desktop_user() {
    for (typed, user, host) in [
        ("rdp://admin@win", "admin", "rdp://win"),
        ("RDP://LAB\\admin@win:3390", "LAB\\admin", "rdp://win:3390"),
        (
            "rdp://admin@example.com@win",
            "admin@example.com",
            "rdp://win",
        ),
        ("admin@rdp://win", "admin", "rdp://win"),
    ] {
        let target = destination_of(typed).unwrap_or_else(|| panic!("{typed}"));
        assert_eq!(
            (target.user.as_deref(), target.host.as_str()),
            (Some(user), host),
            "{typed}"
        );
    }
    // Two users, or a password in the address, which would show on screen.
    for typed in [
        "a@rdp://b@win",
        "rdp://a:made-up@win",
        "rdp://@win",
        "rdp://a@",
    ] {
        assert_eq!(destination_of(typed), None, "{typed}");
    }
    let mut window = window();
    let target = destination_of("rdp://admin@win").unwrap();
    // The window panics on a request for an SSH session.
    window.state_mut().open(target, "");
    window.step();
    assert!(shows(&window, "Remote Desktop to win"));
}

/// The mark also for an IPv6 address, and when a host is listed twice.
#[test]
fn production_wins_for_every_way_a_host_is_listed() {
    let entry = |name: &str, address: &str, tag: &str| HostEntry {
        name: name.to_owned(),
        address: address.to_owned(),
        tag: tag.to_owned(),
        ..HostEntry::default()
    };
    let mut window = window();
    window.state_mut().sidebar.hosts = vec![
        entry("v6", "2001:db8::1", "prod"),
        entry("lab-name", "win.example.com", "lab"),
        entry("live-name", "WIN.example.com.", "win-prod"),
    ];
    for (typed, tag) in [
        ("rdp://2001:db8::1", ""),
        ("rdp://[2001:DB8:0::1]:3390", ""),
        ("rdp://win.example.com", ""),
        // A tag of the SSH configuration for every host does not hide it.
        ("rdp://win.example.com", "lab"),
    ] {
        let target = Target {
            host: typed.to_owned(),
            ..Target::default()
        };
        window.state_mut().open(target, tag);
        let tab = window.state().tabs.last().unwrap();
        assert!(tab.production, "{typed} {tag}");
    }
}

/// What a fake SSH session received.
type Typed = std::rc::Rc<std::cell::RefCell<Vec<tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>>>>;

/// A window whose SSH sessions only record; Remote Desktop is real.
fn window_with_terminals() -> (Window, Typed) {
    let typed = Typed::default();
    let made = typed.clone();
    let workspace = Workspace::new(Box::new(move |target: &Target, _| {
        assert!(
            !target.host.starts_with("rdp://"),
            "no SSH to {}",
            target.host
        );
        let (_, events) = tokio::sync::mpsc::channel(1);
        let (input, received) = tokio::sync::mpsc::unbounded_channel();
        let (size, _) = tokio::sync::watch::channel((80, 24));
        made.borrow_mut().push(received);
        Session {
            events,
            input,
            size,
            breaks: None,
            files: None,
        }
    }));
    let window = Harness::builder()
        .with_size(egui::vec2(1200.0, 700.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    (window, typed)
}

/// Beside a terminal only the focused pane is typed into, and a remote screen
/// takes no part in sending to several.
#[test]
fn beside_a_terminal_only_the_focused_pane_gets_the_keys() {
    let remote = remote();
    let (mut window, typed) = window_with_terminals();
    let _vault = vault(&mut window, "panes", &remote, Some(UNTIL));
    let terminal = Target {
        host: "box".to_owned(),
        ..Target::default()
    };
    window.state_mut().open(terminal, "");
    window.state_mut().open(remote.target(), "");
    connect(&mut window);
    trust(&mut window);
    assert!(window.query_by_label("Send to box too").is_some());
    assert!(!shows(&window, "Send to tester@rdp://"));

    // More than half of the window of 1000 wide: not yet split.
    resized(&mut window, &remote, "the screen to fit", |w| w > 600);
    window.get_by_label("Split right").click();
    window.run_steps(5);
    assert_eq!(window.state().active, 0);
    resized(&mut window, &remote, "the smaller screen", |w| w < 600);
    let before = remote.inputs().len();
    window.key_press(Key::F5);
    window.event(Event::Text("ls".to_owned()));
    window.run_steps(5);
    std::thread::sleep(Duration::from_millis(200));
    let text: Vec<u8> = std::iter::from_fn(|| typed.borrow_mut()[0].try_recv().ok())
        .flatten()
        .collect();
    assert!(text.ends_with(b"ls"), "{text:?}");
    assert_eq!(remote.inputs().len(), before, "{:?}", remote.inputs());

    window.state_mut().active = 1;
    window.run_steps(5);
    window.event(Event::Text("x".to_owned()));
    until(&mut window, "the key", |_| remote.inputs().len() > before);
    assert!(typed.borrow_mut()[0].try_recv().is_err());
}

/// Restored from the layout: the login screen only after a click, never SSH.
#[test]
fn a_restored_remote_desktop_tab_waits_for_a_click() {
    let remote = remote();
    let directory = std::env::temp_dir().join(format!("rdp-ui-restore-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    let _vault = Vault(directory.clone());
    let secret = format!("made-restore-{:?}", Instant::now());
    let unlock = |window: &mut Window| {
        window.state_mut().use_data(directory.clone());
        window.run_steps(3);
        window.event(Event::Text(secret.clone()));
        window.run_steps(3);
        window.key_press(Key::Enter);
        window.run_steps(3);
        assert!(window.state().storage.is_some());
    };
    drop(Storage::create(&directory, &secret).unwrap());
    let (mut first, _) = window_with_terminals();
    unlock(&mut first);
    first.state_mut().sidebar.hosts = vec![HostEntry {
        name: "win".to_owned(),
        address: "127.0.0.1".to_owned(),
        tag: "prod".to_owned(),
        ..HostEntry::default()
    }];
    first.state_mut().open(remote.target(), "");
    first.run_steps(3);
    drop(first);

    let (mut window, typed) = window_with_terminals();
    unlock(&mut window);
    assert!(window.state().tabs[0].production);
    assert!(window.query_by_label("User").is_none());
    click(&mut window, "Connect");
    window.run_steps(3);
    assert!(shows(&window, "Remote Desktop to 127.0.0.1"));
    assert_eq!(remote.received(), 0);
    assert!(typed.borrow().is_empty());
    let log = data(&window).log.clone();
    assert!(
        log.iter()
            .filter(|e| e.what.starts_with("session opened: "))
            .count()
            >= 2
    );
}

#[test]
fn wipe_all_ends_a_remote_desktop_tab() {
    let remote = remote();
    let mut window = window();
    let vault = vault(&mut window, "wiped", &remote, Some(UNTIL));
    window.state_mut().open(remote.target(), "");
    connect(&mut window);
    trust(&mut window);
    window
        .state_mut()
        .storage
        .as_mut()
        .unwrap()
        .save(Default::default())
        .unwrap();
    window.state_mut().wipe.directory = Some(vault.0.clone());
    window.state_mut().wipe.open = true;
    window.state_mut().wipe.typed = ssh_manager::lang::ENGLISH.wipe_phrase.to_owned();
    window.run_steps(3);
    click(&mut window, "Destroy now");
    window.run_steps(3);
    assert!(window.state().tabs.is_empty());
    assert!(!vault.0.join("vault").exists());
    until(&mut window, "the hang up", |_| {
        remote
            .commands
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .is_closed()
    });
}
