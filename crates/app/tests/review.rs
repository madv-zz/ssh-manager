//! Deciding on changes of a shared list. All files and names are made up.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::Key;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use ssh_manager::lang::ENGLISH;
use ssh_manager::review::{Field, Item, Kind, Review, Verdict, host_items};
use ssh_manager::session::Session;
use ssh_manager::storage::Storage;
use ssh_manager::workspace::Workspace;
use sync::{Change, Host, List, State};
use tokio::sync::{mpsc, watch};

struct View {
    review: Review,
    applied: Option<Vec<Verdict>>,
}

fn view(items: Vec<Item>) -> Harness<'static, View> {
    let view = View {
        review: Review::new(items, &ENGLISH),
        applied: None,
    };
    let mut harness = Harness::builder()
        .with_size(egui::vec2(800.0, 700.0))
        .build_ui_state(
            |ui, v: &mut View| {
                if let Some(verdicts) = v.review.show(ui, &ENGLISH) {
                    v.applied = Some(verdicts);
                }
            },
            view,
        );
    harness.run();
    harness
}

fn host(id: &str, name: &str, address: &str) -> Host {
    Host {
        id: id.to_owned(),
        name: name.to_owned(),
        address: address.to_owned(),
        port: 22,
        ..Host::default()
    }
}

fn enabled<S>(harness: &Harness<'_, S>, label: &str) -> bool {
    !harness.get_by_label(label).accesskit_node().is_disabled()
}

fn click<S>(harness: &mut Harness<'_, S>, label: &str, nth: usize) {
    harness
        .get_all_by_label(label)
        .nth(nth)
        .expect(label)
        .click();
    harness.run();
}

#[test]
fn nothing_is_decided_without_a_click() {
    let item = |title: &str| Item {
        kind: Kind::New,
        title: title.to_owned(),
        fields: Vec::new(),
        warnings: Vec::new(),
        bulk: true,
        after: Vec::new(),
    };
    let mut harness = view(vec![item("one"), item("two"), item("three")]);
    assert!(!enabled(&harness, "Apply: 0 accepted, 0 rejected"));
    assert!(harness.state().applied.is_none());
    click(&mut harness, "Accept", 0);
    click(&mut harness, "Reject", 2);
    // Choosing is not applying.
    assert!(harness.state().applied.is_none());
    click(&mut harness, "Apply: 1 accepted, 1 rejected", 0);
    let verdicts = harness.state().applied.clone().expect("applied");
    assert_eq!(
        verdicts,
        [
            Verdict {
                index: 0,
                accept: true
            },
            Verdict {
                index: 2,
                accept: false
            }
        ]
    );
    // A second click on a choice takes it back.
    click(&mut harness, "Accept", 0);
    harness.get_by_label("Apply: 0 accepted, 1 rejected");
}

#[test]
fn hostile_values_are_shown_completely_and_plainly() {
    let command = format!("ssh -o ProxyCommand='sh -c {}' x", "z".repeat(100));
    let item = Item {
        kind: Kind::Changed,
        title: "evil\u{202e}txt.exe".to_owned(),
        fields: vec![Field {
            name: "command".to_owned(),
            old: Some("show version".to_owned()),
            new: Some(format!("{command}\nrm\u{200b} -rf\u{1b}[2J")),
        }],
        warnings: Vec::new(),
        bulk: true,
        after: Vec::new(),
    };
    let harness = view(vec![item]);
    harness.get_by_label("Changed: evil\\u{202e}txt.exe");
    harness.get_by_label("    command: was show version");
    harness.get_by_label("rm\\u{200b} -rf\\u{1b}[2J");
    let start = "    command: becomes ssh -o ProxyCommand='sh -c ";
    harness.get_by_label_contains(start);
    // The end of the long line is on a line of its own, not cut off.
    harness.get_by_label_contains("zzzz' x");
}

#[test]
fn bulk_leaves_warned_changes_and_what_they_are_compared_with() {
    // "core" comes back under another id and address; the old one is removed.
    let changes = vec![
        Change {
            old: Some(host("a", "core", "core.example.com")),
            new: None,
            warnings: Vec::new(),
        },
        Change {
            old: None,
            new: Some(host("b", "core", "other.example.net")),
            warnings: vec![sync::Warning::Address],
        },
        Change {
            old: None,
            new: Some(host("c", "desk", "desk.example.com")),
            warnings: Vec::new(),
        },
    ];
    let mut harness = view(host_items(&changes, &ENGLISH));
    harness.get_by_label("Warning: another address or port");
    click(&mut harness, "Accept all without warnings (1)", 0);
    harness.get_by_label("Apply: 1 accepted, 0 rejected");
    // Accepting the removal alone would take the warning away.
    click(&mut harness, "Accept", 0);
    assert!(!enabled(&harness, "Apply: 2 accepted, 0 rejected"));
    click(&mut harness, "Reject", 1);
    assert!(enabled(&harness, "Apply: 2 accepted, 1 rejected"));
}

/// A new random text every time, so that no password is in the source.
fn secret() -> String {
    let bytes = vault::new_key_file().expect("random");
    bytes[..16].iter().map(|b| format!("{b:02x}")).collect()
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("app-review-{}-{name}", std::process::id()));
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

fn workspace(data: &Path, password: &str) -> Harness<'static, Workspace> {
    let mut workspace = Workspace::new(Box::new(|_, _| {
        let (_, events) = mpsc::channel(1);
        let (input, _) = mpsc::unbounded_channel();
        let (size, _) = watch::channel((80, 24));
        Session {
            events,
            input,
            size,
            breaks: None,
            files: None,
        }
    }));
    workspace.use_data(data.to_owned());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(900.0, 800.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    harness.run();
    harness.event(egui::Event::Text(password.to_owned()));
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert!(harness.state().gate.is_none());
    harness.state_mut().ask_profile = false;
    harness.run();
    harness
}

fn fetch(harness: &mut Harness<'_, Workspace>, path: &Path) {
    harness.state_mut().shared.open = true;
    harness
        .state_mut()
        .shared
        .set_path(path.to_str().expect("path"));
    harness.run();
    click(harness, "Fetch", 0);
    let until = Instant::now() + Duration::from_secs(20);
    while harness.state().shared.fetching() {
        assert!(Instant::now() < until, "never fetched");
        std::thread::sleep(Duration::from_millis(10));
        harness.run();
    }
    harness.run();
}

fn accepted(harness: &Harness<'_, Workspace>) -> Vec<String> {
    let data = &harness.state().storage.as_ref().expect("open").data;
    data.shared
        .iter()
        .flat_map(|list| {
            let state = State::from_toml(&list.state).expect("state");
            state.hosts().map(|h| h.name.clone()).collect::<Vec<_>>()
        })
        .collect()
}

fn write(path: &Path, hosts: Vec<Host>) {
    let list = List::new(sync::Access::Everyone, hosts).expect("list");
    fs::write(path, list.to_toml().expect("toml")).expect("write");
}

#[test]
fn a_shared_list_is_taken_over_change_by_change_and_remembered() {
    let dir = Dir::new("flow");
    let data = dir.0.join("data");
    let password = secret();
    drop(Storage::create(&data, &password).expect("create"));
    let list = dir.0.join("hosts.toml");
    let mut two = host("2", "beta", "beta.example.com");
    two.jump = Some("jump.example.com".to_owned());
    write(&list, vec![host("1", "alpha", "alpha.example.com"), two]);

    let mut harness = workspace(&data, &password);
    fetch(&mut harness, &dir.0);
    harness.get_by_label("New: alpha (1)");
    harness.get_by_label("    jump host: jump.example.com");
    harness.get_by_label("Warning: another jump host");
    // Looking takes nothing over.
    assert!(accepted(&harness).is_empty());

    click(&mut harness, "Accept", 0);
    click(&mut harness, "Reject", 1);
    assert!(accepted(&harness).is_empty());
    click(&mut harness, "Apply: 1 accepted, 1 rejected", 0);
    harness.get_by_label("Accepted: 1. Rejected: 1.");
    harness.get_by_label("No changes.");
    assert_eq!(accepted(&harness), ["alpha"]);

    // Stored in the vault: the rejected one stays away after a restart.
    drop(harness);
    let mut harness = workspace(&data, &password);
    assert_eq!(accepted(&harness), ["alpha"]);
    fetch(&mut harness, &dir.0);
    harness.get_by_label("No changes.");

    // Until the list changes it.
    write(&list, vec![host("2", "beta", "beta.example.com")]);
    fetch(&mut harness, &dir.0);
    harness.get_by_label("Removed: alpha (1)");
    harness.get_by_label("New: beta (2)");
    assert_eq!(accepted(&harness), ["alpha"]);

    // Locked, nothing of it stays on screen.
    harness.state_mut().lock();
    harness.run();
    assert!(harness.query_by_label("New: beta (2)").is_none());
    assert!(!harness.state().shared.open);
}

#[test]
fn a_file_that_is_no_list_is_refused() {
    let dir = Dir::new("refused");
    let data = dir.0.join("data");
    let password = secret();
    drop(Storage::create(&data, &password).expect("create"));
    let file = dir.0.join("hosts.toml");
    fs::write(&file, "version = 1\nproxy_command = \"run\"\n").expect("write");
    let mut harness = workspace(&data, &password);
    fetch(&mut harness, &file);
    harness.get_by_label_contains("This is not a host list");
    assert!(accepted(&harness).is_empty());
}
