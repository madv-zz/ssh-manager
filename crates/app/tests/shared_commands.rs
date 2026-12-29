//! Shared commands: fetched on request, decided on one by one, and never run by
//! themselves. All names and commands are made up.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use egui::Key;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::cli::Target;
use ssh_manager::session::Session;
use ssh_manager::shared_commands::{Failure, parse};
use ssh_manager::storage::Storage;
use ssh_manager::window::View;
use ssh_manager::workspace::{Tab, Workspace};
use tokio::sync::{mpsc, watch};

/// A new random text every time, so that no password is in the source.
fn secret() -> String {
    let bytes = vault::new_key_file().expect("random");
    bytes[..16].iter().map(|b| format!("{b:02x}")).collect()
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("app-commands-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("dir");
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn file(commands: &[(&str, &str)]) -> String {
    let mut text = "version = 1\n".to_owned();
    for (name, command) in commands {
        text.push_str(&format!(
            "[[command]]\nname = \"{name}\"\ntext = \"{command}\"\n"
        ));
    }
    text
}

/// Everything that went to the session.
type Sent = Rc<RefCell<Option<mpsc::UnboundedReceiver<Vec<u8>>>>>;

fn workspace(data: &Path) -> (Harness<'static, Workspace>, Sent) {
    let sent = Sent::default();
    let mut workspace = Workspace::new(Box::new(|_: &Target, _| unreachable!("no connection")));
    workspace.use_data(data.to_owned());
    let (events_out, events) = mpsc::channel(1);
    let (input, received) = mpsc::unbounded_channel();
    let (size, _) = watch::channel((80, 24));
    *sent.borrow_mut() = Some(received);
    std::mem::forget(events_out);
    workspace.add(Tab {
        title: "lab".to_owned(),
        target: None,
        production: false,
        view: View {
            session: Some(Session {
                events,
                input,
                size,
                breaks: None,
                files: None,
            }),
            ..View::default()
        },
    });
    let harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 800.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    (harness, sent)
}

fn unlock(harness: &mut Harness<'_, Workspace>, password: &str) {
    harness.run();
    harness.event(egui::Event::Text(password.to_owned()));
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert!(harness.state().gate.is_none());
    harness.state_mut().ask_profile = false;
    harness.run();
}

fn click(harness: &mut Harness<'_, Workspace>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

/// Open the window on the shared part.
fn open(harness: &mut Harness<'_, Workspace>) {
    harness.state_mut().commands.open = true;
    harness.run();
    click(harness, "Shared commands");
}

fn fetch(harness: &mut Harness<'_, Workspace>) {
    harness.get_by_label("Fetch commands").click();
    harness.step();
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        harness.run();
        if !harness.state().commands.shared.fetching() {
            break;
        }
        assert!(Instant::now() < until, "never read");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn accepted(harness: &Harness<'_, Workspace>) -> Vec<(String, String)> {
    let storage = harness.state().storage.as_ref().expect("open");
    let accepted = &storage.data.shared_commands.accepted;
    accepted
        .iter()
        .map(|c| (c.name.clone(), c.text.clone()))
        .collect()
}

fn pair(name: &str, text: &str) -> (String, String) {
    (name.to_owned(), text.to_owned())
}

fn nothing_sent(sent: &Sent) {
    assert!(
        sent.borrow_mut()
            .as_mut()
            .expect("input")
            .try_recv()
            .is_err()
    );
}

#[test]
fn accepted_by_hand_and_never_run_by_themselves() {
    let dir = Dir::new("flow");
    let data = dir.0.join("data");
    let password = secret();
    drop(Storage::create(&data, &password).expect("create"));
    let list = dir.0.join("commands.toml");
    fs::write(
        &list,
        file(&[("reboot", "reload"), ("uplink", "show interface {{port}}")]),
    )
    .expect("write");

    let (mut harness, sent) = workspace(&data);
    unlock(&mut harness, &password);
    open(&mut harness);
    let field = harness.get_by_label("File with commands");
    field.focus();
    harness.run();
    harness.event(egui::Event::Text(list.to_str().expect("path").to_owned()));
    harness.run();
    fetch(&mut harness);
    harness.get_by_label("New: reboot");
    harness.get_by_label("    commands: reload");
    // Shown, not taken over.
    assert!(accepted(&harness).is_empty());

    // The second one is taken, the first refused.
    harness
        .get_all_by_label("Reject")
        .next()
        .expect("first")
        .click();
    harness.run();
    harness
        .get_all_by_label("Accept")
        .nth(1)
        .expect("second")
        .click();
    harness.run();
    click(&mut harness, "Apply: 1 accepted, 1 rejected");
    let uplink = pair("uplink", "show interface {{port}}");
    assert_eq!(accepted(&harness), std::slice::from_ref(&uplink));
    nothing_sent(&sent);

    // Choosing it fills the line panel; still nothing is sent.
    click(&mut harness, "uplink");
    harness.get_by_label("port").focus();
    harness.run();
    harness.event(egui::Event::Text("ge1".to_owned()));
    harness.run();
    let lines = &harness.state().tabs[0].view.lines;
    assert!(!lines.open);
    // A block that was paused halfway goes with the text it came from.
    let lines = &mut harness.state_mut().tabs[0].view.lines;
    lines.load("one\ntwo\n");
    lines.open = false;
    lines.start(std::time::Instant::now());
    lines.pause();
    harness.run();
    click(&mut harness, "Put in the line panel");
    let lines = &harness.state().tabs[0].view.lines;
    assert!(lines.open && !lines.running());
    assert_eq!(lines.text, "show interface ge1");
    nothing_sent(&sent);

    // Another text under the same name is warned about and not in the bulk;
    // what was refused stays so.
    fs::write(
        &list,
        file(&[("reboot", "reload"), ("uplink", "erase startup")]),
    )
    .expect("write");
    harness.state_mut().commands.open = true;
    harness.run();
    fetch(&mut harness);
    harness.get_by_label("Changed: uplink");
    harness.get_by_label("Warning: a command you have now does something else");
    harness.get_by_label("Accept all without warnings (0)");
    assert!(harness.query_by_label("New: reboot").is_none());
    assert_eq!(accepted(&harness), std::slice::from_ref(&uplink));

    // Kept without the file, after locking.
    fs::remove_file(&list).expect("remove");
    harness.state_mut().lock();
    harness.run();
    unlock(&mut harness, &password);
    assert_eq!(accepted(&harness), [uplink]);
    nothing_sent(&sent);
}

#[test]
fn hostile_or_broken_files_are_refused_whole() {
    assert_eq!(
        parse(&file(&[("a", "ok")]).into_bytes()).map(|s| s.len()),
        Ok(1)
    );
    for (name, command) in [
        ("a", "show\\rreload"),
        ("a", "show\\u001b[2J"),
        ("a", "show\\treload"),
        ("a", "show \\u202ereload"),
        ("a\\u200b", "show"),
        ("", "show"),
        ("a", ""),
    ] {
        assert_eq!(
            parse(file(&[(name, command)]).as_bytes()),
            Err(Failure::Invalid),
            "{name:?} {command:?}"
        );
    }
    let double = file(&[("a", "one"), ("a", "two")]);
    assert_eq!(parse(double.as_bytes()), Err(Failure::Invalid));
    assert_eq!(parse(b"version = 2\nrun = true"), Err(Failure::Newer));
    let extra = file(&[("a", "one")]) + "run = true\n";
    assert_eq!(parse(extra.as_bytes()), Err(Failure::Format));
    assert_eq!(parse(&vec![b'#'; 600 * 1024]), Err(Failure::TooLarge));
}
