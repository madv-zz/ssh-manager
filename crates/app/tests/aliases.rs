//! Command aliases, with a device that only says and records what a test lets
//! it.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use egui::{Event, Key};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::aliases::{Aliases, starter};
use ssh_manager::cli::Target;
use ssh_manager::session::{Event as FromSession, Session};
use ssh_manager::storage::{Data, Storage};
use ssh_manager::workspace::Workspace;
use tokio::sync::{mpsc, watch};

struct Remote {
    events: mpsc::Sender<FromSession>,
    typed: mpsc::UnboundedReceiver<Vec<u8>>,
}

type Remotes = Rc<RefCell<Vec<Remote>>>;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn secret() -> String {
    format!("{:?}", &vault::new_key_file().expect("random")[..16])
}

/// A window with a vault, and a session for each `(host, tag)`.
fn workspace(
    name: &str,
    on: bool,
    hosts: &[(&str, &str)],
) -> (Harness<'static, Workspace>, Remotes, Dir) {
    let dir = Dir(std::env::temp_dir().join(format!("app-alias-{}-{name}", std::process::id())));
    let _ = fs::remove_dir_all(&dir.0);
    let mut storage = Storage::create(&dir.0, &secret()).expect("create");
    storage.data.aliases.on = on;
    let remotes = Remotes::default();
    let made = remotes.clone();
    let mut workspace = Workspace::new(Box::new(move |_: &Target, _| {
        let (events_in, events) = mpsc::channel(64);
        let (input, typed) = mpsc::unbounded_channel();
        let (size, _) = watch::channel((80, 24));
        made.borrow_mut().push(Remote {
            events: events_in,
            typed,
        });
        Session {
            events,
            input,
            size,
            breaks: None,
            files: None,
        }
    }));
    workspace.storage = Some(storage);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 700.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    for (host, tag) in hosts {
        let target = Target {
            host: (*host).to_owned(),
            ..Target::default()
        };
        harness.state_mut().open(target, tag);
    }
    harness.run();
    (harness, remotes, dir)
}

fn typed(remotes: &Remotes, index: usize) -> String {
    let bytes: Vec<u8> = std::iter::from_fn(|| remotes.borrow_mut()[index].typed.try_recv().ok())
        .flatten()
        .collect();
    String::from_utf8(bytes).expect("text")
}

fn says(harness: &mut Harness<'static, Workspace>, remotes: &Remotes, index: usize, text: &str) {
    let output = FromSession::Output(text.as_bytes().to_vec());
    remotes.borrow()[index]
        .events
        .try_send(output)
        .expect("room");
    harness.run();
}

fn type_text(harness: &mut Harness<'static, Workspace>, text: &str) {
    harness.event(Event::Text(text.into()));
    harness.run();
}

fn press(harness: &mut Harness<'static, Workspace>, key: Key) {
    harness.key_press(key);
    harness.run();
}

fn erased(alias: &str, command: &str) -> String {
    format!("{}{command}\r", "\x7f".repeat(alias.len()))
}

/// The device shows `prompt`, the user types `text`, the device echoes it and
/// Enter is pressed. Returns what Enter sent.
fn enter(
    harness: &mut Harness<'static, Workspace>,
    remotes: &Remotes,
    prompt: &str,
    text: &str,
) -> String {
    says(harness, remotes, 0, &format!("\r\n{prompt}"));
    type_text(harness, text);
    says(harness, remotes, 0, text);
    assert_eq!(typed(remotes, 0), text);
    press(harness, Key::Enter);
    typed(remotes, 0)
}

#[test]
fn an_alias_becomes_the_command_of_the_device_type() {
    for (tag, prompt, command) in [
        ("vrp", "<sw1>", "display ip routing-table"),
        ("vrp", "[~sw1]", "display ip routing-table"),
        ("comware", "<sw2>", "display ip routing-table"),
        ("ios", "sw3#", "show ip route"),
        ("junos", "admin@sw4> ", "show route"),
    ] {
        let (mut harness, remotes, _dir) = workspace("vendor", true, &[("sw", tag)]);
        let sent = enter(&mut harness, &remotes, prompt, "sh ip route");
        assert_eq!(sent, erased("sh ip route", command), "{tag} {prompt}");
    }
}

#[test]
fn off_or_of_unknown_type_sends_what_was_typed() {
    let (mut harness, remotes, _dir) = workspace("off", false, &[("sw", "vrp")]);
    assert_eq!(enter(&mut harness, &remotes, "<sw1>", "sh ver"), "\r");

    let (mut harness, remotes, _dir) = workspace("unknown", true, &[("sw", "")]);
    assert_eq!(enter(&mut harness, &remotes, "<sw1>", "sh ver"), "\r");

    // An empty field for the type.
    let (mut harness, remotes, _dir) = workspace("linux", true, &[("sw", "linux")]);
    assert_eq!(enter(&mut harness, &remotes, "me@sw1:~$ ", "sh ver"), "\r");
}

#[test]
fn only_a_whole_line_at_a_command_prompt_is_replaced() {
    for (tag, before, text) in [
        ("vrp", "Password:", "sh ver"),
        ("vrp", "Are you sure? [Y/N]:", "sh ver"),
        ("vrp", "[Y/N]", "sh ver"),
        ("vrp", "  ---- More ----", "sh ver"),
        ("ios", "Continue? [confirm]", "sh ver"),
        ("ios", "Description: ", "sh ver"),
        ("ios", "", "sh ver"),
        ("ios", "sw3#", "no sh ver"),
        ("ios", "sw3#", "sh ver "),
        ("ios", "sw3#", "sh  ver"),
        // A full-screen program.
        ("ios", "\x1b[?1049hsw3#", "sh ver"),
    ] {
        let (mut harness, remotes, _dir) = workspace("prompt", true, &[("sw", tag)]);
        let sent = enter(&mut harness, &remotes, before, text);
        assert_eq!(sent, "\r", "{before:?} {text:?}");
    }
}

#[test]
fn what_the_screen_does_not_confirm_goes_as_typed() {
    let (mut harness, remotes, _dir) = workspace("echo", true, &[("sw", "vrp")]);
    // No echo at all, then only a part of it.
    says(&mut harness, &remotes, 0, "\r\n<sw1>");
    type_text(&mut harness, "sh ver");
    press(&mut harness, Key::Enter);
    assert_eq!(typed(&remotes, 0), "sh ver\r");

    says(&mut harness, &remotes, 0, "\r\n<sw1>");
    type_text(&mut harness, "sh ver");
    says(&mut harness, &remotes, 0, "sh ve");
    press(&mut harness, Key::Enter);
    assert_eq!(typed(&remotes, 0), "sh ver\r");

    // More was typed than the screen shows yet.
    says(&mut harness, &remotes, 0, "\r\n<sw1>");
    type_text(&mut harness, "sh verx");
    says(&mut harness, &remotes, 0, "sh ver");
    press(&mut harness, Key::Enter);
    assert_eq!(typed(&remotes, 0), "sh verx\r");

    // From the history of the device: on screen, but not typed here.
    says(&mut harness, &remotes, 0, "\r\n<sw1>");
    press(&mut harness, Key::ArrowUp);
    says(&mut harness, &remotes, 0, "sh ver");
    press(&mut harness, Key::Enter);
    assert_eq!(typed(&remotes, 0), "\x1b[A\r");

    // Completed by the device.
    says(&mut harness, &remotes, 0, "\r\n<sw1>");
    type_text(&mut harness, "sh v");
    press(&mut harness, Key::Tab);
    says(&mut harness, &remotes, 0, "sh ver");
    press(&mut harness, Key::Enter);
    assert_eq!(typed(&remotes, 0), "sh v\t\r");

    // A mistake taken back with Backspace is fine.
    says(&mut harness, &remotes, 0, "\r\n<sw1>");
    type_text(&mut harness, "sh vex");
    press(&mut harness, Key::Backspace);
    type_text(&mut harness, "r");
    says(&mut harness, &remotes, 0, "sh vex\x08 \x08r");
    typed(&remotes, 0);
    press(&mut harness, Key::Enter);
    assert_eq!(typed(&remotes, 0), erased("sh ver", "display version"));

    // The screen still shows that line, and the device has not answered.
    type_text(&mut harness, "sh ver");
    press(&mut harness, Key::Enter);
    assert_eq!(typed(&remotes, 0), "sh ver\r");
}

#[test]
fn each_receiver_is_translated_by_its_own_type_or_none_is() {
    let hosts = [("core", "vrp"), ("edge", "junos"), ("other", "")];
    let (mut harness, remotes, _dir) = workspace("multi", true, &hosts);
    for (host, _) in hosts {
        harness.get_by_label(&format!("Send to {host} too")).click();
        harness.run();
    }
    let prompts = ["<core>", "admin@edge> ", "other$ "];
    let round = |harness: &mut Harness<'static, Workspace>, echoing: usize| {
        for (index, prompt) in prompts.iter().enumerate() {
            says(harness, &remotes, index, &format!("\r\n{prompt}"));
        }
        type_text(harness, "sh ver");
        for index in 0..echoing {
            says(harness, &remotes, index, "sh ver");
        }
        press(harness, Key::Enter);
        [0, 1, 2].map(|index| typed(&remotes, index))
    };
    let all = round(&mut harness, 3);
    let replaced = |command| format!("sh ver{}", erased("sh ver", command));
    assert_eq!(all[0], replaced("display version"));
    assert_eq!(all[1], replaced("show version"));
    assert_eq!(all[2], "sh ver\r");
    // One receiver with a command has not echoed: nothing is replaced anywhere.
    let one = round(&mut harness, 1);
    assert_eq!(one, ["sh ver\r", "sh ver\r", "sh ver\r"]);
}

#[test]
fn lines_sent_one_by_one_are_translated() {
    let (mut harness, remotes, _dir) = workspace("lines", true, &[("sw", "ios")]);
    says(&mut harness, &remotes, 0, "\r\nsw3#");
    let lines = &mut harness.state_mut().tabs[0].view.lines;
    lines.load("sh ver\nsh arp\nshow clock");
    lines.start(Instant::now());
    harness.run();
    assert_eq!(typed(&remotes, 0), "show version\r");
    says(&mut harness, &remotes, 0, "show version\r\nIOS\r\nsw3#");
    harness.run();
    assert_eq!(typed(&remotes, 0), "show arp\r");
    says(&mut harness, &remotes, 0, "show arp\r\nsw3#");
    harness.run();
    assert_eq!(typed(&remotes, 0), "show clock\r");
}

#[test]
fn a_line_sent_at_a_question_stays_as_it_is() {
    let (mut harness, remotes, _dir) = workspace("question", true, &[("sw", "ios")]);
    says(&mut harness, &remotes, 0, "\r\nPassword:");
    let lines = &mut harness.state_mut().tabs[0].view.lines;
    lines.load("sh ver");
    lines.start(Instant::now());
    harness.run();
    assert_eq!(typed(&remotes, 0), "sh ver\r");
}

#[test]
fn the_window_switches_on_edits_and_restores() {
    let (mut harness, _remotes, _dir) = workspace("window", false, &[]);
    harness.get_by_label("Tools").click();
    harness.run();
    harness.get_by_label("Command aliases").click();
    harness.run();
    harness.get_by_label("Replace aliases on Enter").click();
    harness.run();
    harness.get_by_label("Add").click();
    harness.run();
    let count = starter().len();
    let data = |harness: &Harness<'static, Workspace>| {
        let storage = harness.state().storage.as_ref().expect("vault");
        storage.data.aliases.clone()
    };
    assert!(data(&harness).on);
    assert_eq!(data(&harness).list.len(), count + 1);
    harness
        .get_all_by_label("Delete")
        .next()
        .expect("a row")
        .click();
    harness.run();
    assert_eq!(data(&harness).list.len(), count + 1, "not before a yes");
    harness.get_by_label("Really delete").click();
    harness.run();
    assert_eq!(data(&harness).list.len(), count);
    harness.get_by_label("Restore starter set").click();
    harness.run();
    let after = data(&harness);
    assert_eq!(after.list.len(), count + 1);
    assert_eq!(after.list[..count], starter());
}

#[test]
fn aliases_are_stored_and_an_older_vault_gets_the_starter_set_switched_off() {
    let old: Data = toml::from_str("").expect("read");
    assert!(!old.aliases.on);
    assert_eq!(old.aliases.list, starter());

    let dir = Dir(std::env::temp_dir().join(format!("app-alias-{}-kept", std::process::id())));
    let _ = fs::remove_dir_all(&dir.0);
    let password = secret();
    let mut storage = Storage::create(&dir.0, &password).expect("create");
    let kept = Aliases {
        on: true,
        list: Vec::new(),
    };
    storage.data.aliases = kept.clone();
    storage.save(Default::default()).expect("save");
    drop(storage);
    let storage = Storage::open(&dir.0, &password).expect("open");
    assert_eq!(storage.data.aliases, kept);
}

/// Nothing in the starter set may change a device.
#[test]
fn the_starter_set_only_shows() {
    for alias in starter() {
        for command in [&alias.huawei, &alias.h3c, &alias.cisco, &alias.juniper] {
            assert!(command.starts_with("show ") || command.starts_with("display "));
            assert!(!command.contains(['|', '>', ';']));
        }
        assert!(alias.linux.is_empty());
    }
}

#[test]
fn a_receiver_with_something_else_typed_stops_the_replacing() {
    let hosts = [("core", "vrp"), ("edge", "junos")];
    let (mut harness, remotes, _dir) = workspace("half", true, &hosts);
    // Something is left on the line of the second session before it is ticked.
    type_text(&mut harness, "x");
    harness.get_by_label("core").click();
    harness.run();
    for (host, _) in hosts {
        harness.get_by_label(&format!("Send to {host} too")).click();
        harness.run();
    }
    for (index, prompt) in ["<core>", "admin@edge> "].into_iter().enumerate() {
        says(&mut harness, &remotes, index, &format!("\r\n{prompt}"));
    }
    type_text(&mut harness, "sh ver");
    for index in 0..2 {
        says(&mut harness, &remotes, index, "sh ver");
    }
    press(&mut harness, Key::Enter);
    assert_eq!(typed(&remotes, 0), "sh ver\r");
    assert_eq!(typed(&remotes, 1), "xsh ver\r");
}

/// Output that arrives in the frame of the Enter, after it was decided what
/// Enter does, cancels the replacement.
#[test]
fn output_after_the_decision_leaves_enter_as_typed() {
    for question in ["\r\nPassword: ", "\r\nContinue? [Y/N]:"] {
        let (mut harness, remotes, _dir) = workspace("late", true, &[("sw", "vrp")]);
        says(&mut harness, &remotes, 0, "\r\n<sw1>");
        type_text(&mut harness, "sh ip route");
        says(&mut harness, &remotes, 0, "sh ip route");
        assert_eq!(typed(&remotes, 0), "sh ip route");
        // One frame takes only so much: the question comes after the first
        // part, which changes nothing on the screen.
        let filler = "\x1b[0m".repeat(70_000);
        for text in [filler.as_str(), question] {
            let output = FromSession::Output(text.as_bytes().to_vec());
            remotes.borrow()[0].events.try_send(output).expect("room");
        }
        harness.key_press(Key::Enter);
        harness.step();
        assert_eq!(typed(&remotes, 0), "\r", "{question}");
    }
}

/// New output of another receiver in the frame of the Enter cancels the
/// replacement for all of them, not for that one alone. Also when it is shown
/// in a pane that is drawn after the one typed in.
#[test]
fn output_for_another_receiver_leaves_enter_as_typed_for_all() {
    for split in [false, true] {
        let hosts = [("edge", "junos"), ("core", "vrp")];
        let (mut harness, remotes, _dir) = workspace("other", true, &hosts);
        if split {
            harness.get_by_label("Split right").click();
            harness.run();
            harness.get_by_label("core").click();
            harness.run();
            assert_eq!(harness.state().panes.shown(), [Some(1), Some(0)]);
        }
        assert_eq!(harness.state().active, 1);
        for (host, _) in hosts {
            harness.get_by_label(&format!("Send to {host} too")).click();
            harness.run();
        }
        for (index, prompt) in ["admin@edge> ", "<core>"].into_iter().enumerate() {
            says(&mut harness, &remotes, index, &format!("\r\n{prompt}"));
        }
        type_text(&mut harness, "sh ver");
        for index in 0..2 {
            says(&mut harness, &remotes, index, "sh ver");
            assert_eq!(typed(&remotes, index), "sh ver");
        }
        let filler = "\x1b[0m".repeat(70_000);
        for text in [filler.as_str(), "\r\nPassword: "] {
            let output = FromSession::Output(text.as_bytes().to_vec());
            remotes.borrow()[0].events.try_send(output).expect("room");
        }
        harness.key_press(Key::Enter);
        harness.step();
        assert_eq!(typed(&remotes, 0), "\r", "the other, split: {split}");
        assert_eq!(typed(&remotes, 1), "\r", "typed in, split: {split}");
    }
}
