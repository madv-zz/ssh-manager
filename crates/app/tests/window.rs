//! The window without a screen: keys, the command line and the questions.

use std::path::PathBuf;

use egui::{Event, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::cli::{self, Command};
use ssh_manager::input::to_bytes;
#[cfg(target_os = "linux")]
use ssh_manager::prefs::Language;
#[cfg(target_os = "linux")]
use ssh_manager::resolve::Environment;
use ssh_manager::session::{Event as FromSession, Session};
use ssh_manager::window::{Question, View};
use tokio::sync::{mpsc, oneshot, watch};

fn press(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// 1A.3
#[test]
fn keys_become_terminal_bytes() {
    let none = Modifiers::NONE;
    let ctrl = Modifiers::CTRL;
    let bytes = |events: &[Event], held| to_bytes(events, held, false);
    assert_eq!(bytes(&[Event::Text("ls".into())], none), b"ls");
    assert_eq!(bytes(&[press(Key::Enter, none)], none), b"\r");
    assert_eq!(bytes(&[press(Key::Tab, none)], none), b"\t");
    assert_eq!(bytes(&[press(Key::D, ctrl)], ctrl), [4]);
    assert_eq!(bytes(&[Event::Copy], ctrl), [3], "Ctrl+C interrupts");
    assert_eq!(bytes(&[Event::Cut], ctrl), [0x18]);
    assert_eq!(bytes(&[Event::Paste("rm\n".into())], ctrl), [0x16]);
    assert_eq!(bytes(&[Event::Text("b".into())], Modifiers::ALT), b"\x1bb");
    // AltGr arrives as Ctrl with Alt and must type the character.
    let altgr = Modifiers::CTRL | Modifiers::ALT;
    assert_eq!(
        bytes(&[press(Key::E, altgr), Event::Text("€".into())], altgr),
        "€".as_bytes()
    );
    // A letter key alone sends nothing; its text event does.
    assert_eq!(bytes(&[press(Key::A, none)], none), b"");
}

#[test]
fn pasting_with_shift_sends_nothing_yet() {
    let held = Modifiers::CTRL | Modifiers::SHIFT;
    let events = [Event::Paste("reload\n".into()), Event::Copy];
    assert_eq!(to_bytes(&events, held, false), b"");
}

#[test]
fn reads_the_command_line() {
    let parse = |args: &[&str]| cli::parse(&args.iter().map(|&a| a.to_owned()).collect::<Vec<_>>());
    assert_eq!(parse(&[]), Some(Command::Open));
    assert_eq!(
        parse(&["show", "a.txt"]),
        Some(Command::Show(PathBuf::from("a.txt")))
    );
    let Some(Command::Connect(target)) = parse(&["connect", "a@b@192.0.2.1", "-i", "k"]) else {
        panic!("connect");
    };
    assert_eq!(
        (target.user.as_deref(), target.host.as_str(), target.port),
        (Some("a@b"), "192.0.2.1", None)
    );
    assert!(
        parse(&["connect", "sw1"]).is_some(),
        "the rest comes from the config"
    );
    for wrong in [
        &["connect", "a@"][..],
        &["connect", "@h"],
        &["connect", "-oProxyCommand=x"],
        &["connect", "a@h", "-i"],
        &["connect", "a@h", "-p", "0"],
        &["connect", "a@h", "-p", "70000"],
        &["connect", "a@h", "--password", "x"],
    ] {
        assert_eq!(parse(wrong), None, "{wrong:?}");
    }
}

/// A view with a session whose events the test sends itself.
fn view() -> (
    View,
    mpsc::Sender<FromSession>,
    mpsc::UnboundedReceiver<Vec<u8>>,
) {
    let (events_in, events) = mpsc::channel(8);
    let (input, input_out) = mpsc::unbounded_channel();
    let (size, _) = watch::channel((80, 24));
    let session = Session {
        events,
        input,
        size,
        breaks: None,
        files: None,
    };
    let view = View {
        session: Some(session),
        ..View::default()
    };
    (view, events_in, input_out)
}

fn ask_host_key(events: &mpsc::Sender<FromSession>) -> oneshot::Receiver<bool> {
    let (answer, decision) = oneshot::channel();
    let question = FromSession::HostKey {
        host: "h".to_owned(),
        fingerprint: "SHA256:test".to_owned(),
        line: "h ssh-ed25519 AAAA\n".to_owned(),
        answer,
    };
    events.try_send(question).expect("room");
    decision
}

/// 1A.5: the key is only trusted after a click, and typing goes nowhere while
/// the question is open.
#[test]
fn an_unknown_host_key_is_asked() {
    for (button, trusted) in [("Trust this once", true), ("Do not connect", false)] {
        let (view, events, mut typed) = view();
        let mut harness = Harness::new_ui_state(|ui, view: &mut View| view.ui(ui), view);
        let mut decision = ask_host_key(&events);
        harness.run();
        harness.event(Event::Text("y".into()));
        harness.key_press(Key::Enter);
        harness.run();
        assert!(decision.try_recv().is_err(), "Enter must not answer");
        assert!(
            typed.try_recv().is_err(),
            "nothing typed reaches the session"
        );
        harness.get_by_label(button).click();
        harness.run();
        assert_eq!(decision.try_recv(), Ok(trusted));
        assert!(harness.state().question.is_none());
    }
}

#[test]
fn escape_refuses_the_host_key() {
    let (view, events, _typed) = view();
    let mut harness = Harness::new_ui_state(|ui, view: &mut View| view.ui(ui), view);
    let mut decision = ask_host_key(&events);
    harness.run();
    harness.key_press(Key::Escape);
    harness.run();
    assert_eq!(decision.try_recv(), Ok(false));
}

#[test]
fn output_is_shown_and_device_questions_are_answered() {
    let (view, events, mut typed) = view();
    let mut harness = Harness::new_ui_state(|ui, view: &mut View| view.ui(ui), view);
    events
        .try_send(FromSession::Output(b"hello\x1b[6n".to_vec()))
        .expect("room");
    harness.run();
    assert_eq!(harness.state().terminal.row_text(0), "hello");
    assert_eq!(typed.try_recv().ok(), Some(b"\x1b[1;6R".to_vec()));
    events
        .try_send(FromSession::Closed("Session ended.".to_owned()))
        .expect("room");
    harness.run();
    harness.get_by_label("Session ended. Press Enter to connect again.");
    assert!(!matches!(
        harness.state().question,
        Some(Question::HostKey { .. })
    ));
}

fn harness<'a>(view: View) -> Harness<'a, View> {
    Harness::new_ui_state(|ui, view: &mut View| view.ui(ui), view)
}

/// 1E.6: what would press Enter is only sent after a yes; the rest goes at
/// once.
#[test]
fn pasting_several_lines_asks_first() {
    let (view, _events, mut typed) = view();
    let mut harness = harness(view);
    harness.state_mut().paste("show version".to_owned());
    harness.run();
    assert_eq!(typed.try_recv().ok(), Some(b"show version".to_vec()));

    // One line that would run at once is shown first as well.
    harness.state_mut().paste("reload\n".to_owned());
    harness.run();
    assert!(typed.try_recv().is_err());
    harness.get_by_label("Cancel").click();
    harness.run();
    assert!(typed.try_recv().is_err());

    for (button, sent) in [("Cancel", None), ("Paste", Some(b"a\rb\r".to_vec()))] {
        harness.state_mut().paste("a\nb\n".to_owned());
        harness.run();
        harness.event(Event::Text("x".into()));
        harness.run();
        assert!(typed.try_recv().is_err(), "nothing before the answer");
        harness.get_by_label(button).click();
        harness.run();
        assert_eq!(typed.try_recv().ok(), sent, "{button}");
        assert!(harness.state().to_paste.is_none());
    }
}

/// 1B.4: typing in the search bar does not reach the session.
#[test]
fn the_search_bar_keeps_the_keys() {
    let (mut view, _events, mut typed) = view();
    view.terminal.feed(b"needle\r\n");
    let mut harness = harness(view);
    let keys = Modifiers::CTRL | Modifiers::SHIFT;
    harness.key_press_modifiers(keys, Key::F);
    harness.run();
    harness.event(Event::Text("need".into()));
    harness.run();
    assert_eq!(
        harness.state().search.as_ref().expect("open").wanted,
        "need"
    );
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(
        harness.state().terminal.selected_text().as_deref(),
        Some("need")
    );
    assert!(typed.try_recv().is_err());
    harness.key_press(Key::Escape);
    harness.run();
    assert!(harness.state().search.is_none());
}

fn drain(typed: &mut mpsc::UnboundedReceiver<Vec<u8>>) -> String {
    std::iter::from_fn(|| typed.try_recv().ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .collect()
}

fn output(events: &mpsc::Sender<FromSession>, text: &str) {
    events
        .try_send(FromSession::Output(text.as_bytes().to_vec()))
        .expect("room");
}

/// 1E.5: one line per Ctrl+Enter; "Send all" waits for the prompt.
#[test]
fn sends_lines_from_the_panel() {
    let (mut view, events, mut typed) = view();
    view.lines.load("a\nb\nc\nd");
    view.lines.vendor = linesender::Vendor::Cisco;
    let mut harness = harness(view);
    harness.run();
    harness.key_press_modifiers(Modifiers::CTRL, Key::Enter);
    harness.run();
    assert_eq!(drain(&mut typed), "a\r");
    harness.get_by_label("Send all").click();
    harness.run();
    assert_eq!(
        drain(&mut typed),
        "b\r",
        "the line already sent is not repeated"
    );
    output(&events, "b\r\nrouter#");
    harness.run();
    assert_eq!(drain(&mut typed), "c\r");
    output(&events, "c\r\n% Invalid input\r\nrouter#");
    harness.run();
    assert_eq!(drain(&mut typed), "");
    harness.get_by_label("Stopped after 2 of 3 sent: error: % Invalid input");
}

/// Enter in the block sends the top line and takes it out.
#[test]
fn enter_sends_a_line_and_takes_it_out() {
    let (mut view, _events, mut typed) = view();
    view.lines.load("a\nb\nc");
    let mut harness = harness(view);
    harness.run();
    let field = harness.get_by_role(egui::accesskit::Role::MultilineTextInput);
    field.focus();
    harness.run();
    for (sent, left) in [("a\r", "b\nc"), ("b\r", "c"), ("c\r", "")] {
        harness.key_press(Key::Enter);
        harness.run();
        assert_eq!(drain(&mut typed), sent);
        assert_eq!(harness.state().lines.text, left);
    }
    // Shift+Enter is an ordinary new line.
    harness.key_press_modifiers(Modifiers::SHIFT, Key::Enter);
    harness.run();
    assert_eq!(drain(&mut typed), "");
    assert_eq!(harness.state().lines.text, "\n");
}

/// Also when the lines were typed and the arrows went back to the top.
#[test]
fn enter_sends_the_line_the_cursor_is_on() {
    let (mut view, _events, mut typed) = view();
    view.lines.load("");
    let mut harness = harness(view);
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::MultilineTextInput)
        .focus();
    harness.run();
    for (number, line) in ["one", "two", "three"].into_iter().enumerate() {
        if number > 0 {
            harness.key_press_modifiers(Modifiers::SHIFT, Key::Enter);
        }
        harness.event(egui::Event::Text(line.to_owned()));
        harness.run();
    }
    harness.key_press(Key::ArrowUp);
    harness.run();
    harness.key_press(Key::ArrowUp);
    harness.run();
    for (sent, left) in [("one\r", "two\nthree"), ("two\r", "three")] {
        harness.key_press(Key::Enter);
        harness.run();
        assert_eq!(drain(&mut typed), sent);
        assert_eq!(harness.state().lines.text, left);
    }
}

/// Typing by hand pauses, and a lost connection stops for good.
#[test]
fn typing_or_losing_the_connection_holds_the_lines() {
    let (mut view, events, mut typed) = view();
    view.lines.load("a\nb");
    view.lines.vendor = linesender::Vendor::Cisco;
    view.lines.start(std::time::Instant::now());
    let mut harness = harness(view);
    harness.run();
    assert_eq!(drain(&mut typed), "a\r");
    // Click the terminal and type.
    harness.event(Event::Text("x".into()));
    harness.run();
    assert_eq!(drain(&mut typed), "x");
    assert_eq!(
        harness.state().lines.state(),
        Some(&linesender::State::Paused)
    );
    events
        .try_send(FromSession::Closed("Session ended.".to_owned()))
        .expect("room");
    harness.run();
    assert!(!harness.state().lines.running());
    assert_eq!(drain(&mut typed), "");
}

/// The paste question can hand the block to the panel instead.
#[test]
fn a_pasted_block_can_go_line_by_line() {
    let (view, _events, mut typed) = view();
    let mut harness = harness(view);
    harness.state_mut().paste("a\nb\n".to_owned());
    harness.run();
    harness.get_by_label("Line by line").click();
    harness.run();
    assert!(harness.state().lines.open);
    assert_eq!(harness.state().lines.text, "a\nb\n");
    assert_eq!(drain(&mut typed), "");
}

/// Telnet and serial take no user name. What names one of them is never read
/// as an SSH destination.
#[test]
fn telnet_and_serial_are_never_taken_for_ssh() {
    let typed = |text: &str| cli::destination_of(text).map(|t| (t.user, t.host));
    let plain = |host: &str| Some((None, host.to_owned()));
    for (text, host) in [
        ("telnet://sw1", "telnet://sw1"),
        ("TELNET://sw1:2007", "telnet://sw1:2007"),
        ("telnet://[2001:db8::1]:99", "telnet://[2001:db8::1]:99"),
        ("serial:/dev/ttyUSB0@115200", "serial:/dev/ttyUSB0@115200"),
        ("Serial:COM3", "serial:COM3"),
    ] {
        assert_eq!(typed(text), plain(host), "{text}");
    }
    for wrong in [
        "telnet://admin@sw1",
        "admin@telnet://sw1",
        "admin@TELNET://sw1",
        "ssh://telnet://sw1",
        "admin@telnet:sw1",
        "admin@serial:COM3",
        "telnet:sw1",
        "telnet://",
        "telnet://-x",
        "telnet://sw1:0",
        "serial:",
        "serial:COM3@fast",
    ] {
        assert_eq!(typed(wrong), None, "{wrong}");
    }
}

/// 3C.4: a pasted block goes to a serial line one line at a time, each after
/// the prompt. A pseudo terminal stands in for the port and the device.
#[cfg(target_os = "linux")]
#[test]
fn a_block_goes_line_by_line_over_a_serial_line() {
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    let (mut device, port) = serial2::SerialPort::pair().expect("pair");
    let name = std::fs::read_link(format!("/proc/self/fd/{}", port.as_raw_fd())).expect("name");
    device
        .set_read_timeout(Duration::from_millis(10))
        .expect("timeout");
    let environment = Environment {
        home: std::env::temp_dir().join("no-such-home"),
        local_user: "user".to_owned(),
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
    };
    let target = cli::Target {
        host: format!("serial:{}", name.display()),
        ..cli::Target::default()
    };
    let view = View {
        session: Some(Session::start(target, environment, (80, 24), || {})),
        ..View::default()
    };
    let mut harness = harness(view);

    // What the device has received once `wanted` bytes arrived and it then
    // stayed quiet.
    let received = |harness: &mut Harness<'_, View>, wanted: usize| {
        let mut got = Vec::new();
        let started = Instant::now();
        let mut quiet = 0;
        while got.len() < wanted || quiet < 20 {
            assert!(started.elapsed() < Duration::from_secs(10), "{got:?}");
            harness.step();
            let mut buffer = [0; 256];
            match device.read(&mut buffer) {
                Ok(n) if n > 0 => {
                    got.extend_from_slice(&buffer[..n]);
                    quiet = 0;
                }
                _ => quiet += 1,
            }
        }
        String::from_utf8(got).expect("text")
    };
    let prompt = |text: &str| device.write_all(text.as_bytes()).expect("write");

    harness
        .state_mut()
        .paste("configure\ninterface g1\nexit\n".to_owned());
    harness.run();
    harness.get_by_label("Line by line").click();
    harness.run();
    assert_eq!(received(&mut harness, 0), "", "nothing is sent yet");
    harness.state_mut().lines.vendor = linesender::Vendor::Cisco;
    harness.get_by_label("Send all").click();
    assert_eq!(received(&mut harness, 10), "configure\r");
    prompt("configure\r\nswitch(config)#");
    assert_eq!(received(&mut harness, 13), "interface g1\r");
    prompt("interface g1\r\nswitch(config-if)#");
    assert_eq!(received(&mut harness, 5), "exit\r");
    prompt("exit\r\nswitch(config)#");
    assert_eq!(received(&mut harness, 0), "", "nothing after the last line");
    assert_eq!(
        harness.state().lines.state(),
        Some(&linesender::State::Done)
    );
}

fn offering() -> (
    Harness<'static, View>,
    mpsc::Sender<FromSession>,
    mpsc::UnboundedReceiver<Vec<u8>>,
) {
    let (mut view, events, typed) = view();
    view.can_remember = true;
    events
        .try_send(FromSession::NeedsException {
            host: "box".to_owned(),
            algorithms: vec!["ssh-rsa".to_owned()],
        })
        .expect("room");
    let mut harness = harness(view);
    harness.run();
    assert_eq!(harness.state().offers.len(), 1);
    (harness, events, typed)
}

#[test]
fn an_offer_goes_when_the_connection_stands() {
    let (mut harness, events, _typed) = offering();
    events
        .try_send(FromSession::Closed("No key.".to_owned()))
        .expect("room");
    harness.run();
    assert_eq!(harness.state().offers.len(), 1, "kept after a failure");

    let (mut harness, events, _typed) = offering();
    let negotiated = ssh::Negotiated {
        cipher: "aes256-ctr".to_owned(),
        key_exchange: "ecdh-sha2-nistp256".to_owned(),
    };
    events
        .try_send(FromSession::Encrypted(negotiated))
        .expect("room");
    harness.run();
    assert!(harness.state().offers.is_empty());
}

#[test]
fn enter_in_the_date_of_an_offer_does_not_reach_the_terminal() {
    let (mut harness, _events, mut typed) = offering();
    harness.get_by_label("Allow with an exception…").click();
    harness.run();
    // The date is the second field.
    let date = harness
        .get_all_by_role(egui::accesskit::Role::TextInput)
        .nth(1)
        .expect("date");
    date.click();
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(drain(&mut typed), "");
}
