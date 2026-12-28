//! Panes and the layout kept in the vault, without a screen or a server.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use egui::{Event, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::cli::Target;
use ssh_manager::session::Session;
use ssh_manager::storage::Storage;
use ssh_manager::workspace::Workspace;
use tokio::sync::{mpsc, watch};

/// The test's end of each started session.
struct Remote {
    host: String,
    _events: mpsc::Sender<ssh_manager::session::Event>,
    typed: mpsc::UnboundedReceiver<Vec<u8>>,
}

type Remotes = Rc<RefCell<Vec<Remote>>>;

fn workspace() -> (Harness<'static, Workspace>, Remotes) {
    let remotes = Remotes::default();
    let made = remotes.clone();
    let workspace = Workspace::new(Box::new(move |target: &Target, _| {
        let (events_in, events) = mpsc::channel(8);
        let (input, typed) = mpsc::unbounded_channel();
        let (size, _) = watch::channel((80, 24));
        made.borrow_mut().push(Remote {
            host: target.host.clone(),
            _events: events_in,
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
    let harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 600.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    (harness, remotes)
}

fn target(host: &str) -> Target {
    Target {
        host: host.to_owned(),
        ..Target::default()
    }
}

fn typed(remotes: &Remotes, index: usize) -> Vec<u8> {
    std::iter::from_fn(|| remotes.borrow_mut()[index].typed.try_recv().ok())
        .flatten()
        .collect()
}

fn type_text(harness: &mut Harness<'static, Workspace>, text: &str) {
    harness.event(Event::Text(text.into()));
    harness.run();
}

/// 3A.1
#[test]
fn panes_side_by_side_and_stacked() {
    let (mut harness, remotes) = workspace();
    harness.state_mut().open(target("alpha"), "");
    harness.state_mut().open(target("beta"), "");
    harness.run();
    harness.get_by_label("Split right").click();
    harness.run();
    // The new pane shows the tab that was not visible, and has the keyboard.
    assert_eq!(harness.state().panes.shown(), [Some(1), Some(0)]);
    assert_eq!(harness.state().active, 0);
    let left = harness.get_by_label("[beta]").rect();
    let right = harness.get_by_label("> [alpha]").rect();
    assert!(left.right() <= right.left(), "{left:?} {right:?}");
    assert!((left.top() - right.top()).abs() < 1.0);
    type_text(&mut harness, "a");
    assert_eq!(typed(&remotes, 0), b"a");
    assert!(typed(&remotes, 1).is_empty());

    // A click moves the keyboard to the other pane.
    harness.get_by_label("[beta]").click();
    harness.run();
    assert_eq!(harness.state().active, 1);
    type_text(&mut harness, "b");
    assert_eq!(typed(&remotes, 1), b"b");
    assert!(typed(&remotes, 0).is_empty());

    harness.get_by_label("Split down").click();
    harness.run();
    // No third tab: the new pane is empty and takes no keys.
    assert_eq!(harness.state().panes.shown(), [Some(1), None, Some(0)]);
    type_text(&mut harness, "c");
    assert!(typed(&remotes, 0).is_empty() && typed(&remotes, 1).is_empty());
    let top = harness.get_by_label("[beta]").rect();
    let below = harness.get_by_label("Empty. Pick a tab or a host.").rect();
    assert!(top.bottom() <= below.top(), "{top:?} {below:?}");

    // A new host goes into the empty pane.
    harness.state_mut().open(target("gamma"), "");
    harness.run();
    assert_eq!(harness.state().panes.shown(), [Some(1), Some(2), Some(0)]);
    type_text(&mut harness, "d");
    assert_eq!(typed(&remotes, 2), b"d");

    // Closing the tab takes its pane with it.
    harness.key_press_modifiers(Modifiers::CTRL | Modifiers::SHIFT, Key::W);
    harness.run();
    assert_eq!(harness.state().tabs.len(), 2);
    assert_eq!(harness.state().panes.count(), 2);
    harness.get_by_label("Close pane").click();
    harness.run();
    assert_eq!(harness.state().panes.count(), 1);
    assert_eq!(harness.state().tabs.len(), 2);
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A password made for this run.
fn secret() -> String {
    format!(
        "test-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    )
}

fn unlock(harness: &mut Harness<'static, Workspace>, password: &str) {
    harness.run();
    harness.event(Event::Text(password.into()));
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert!(harness.state().storage.is_some());
}

/// 3A.2
#[test]
fn the_layout_comes_back_and_connects_only_after_a_click() {
    let dir = Dir(std::env::temp_dir().join(format!("panes-{}", std::process::id())));
    let _ = fs::remove_dir_all(&dir.0);
    let password = secret();
    drop(Storage::create(&dir.0, &password).expect("create"));

    let (mut harness, remotes) = workspace();
    harness.state_mut().use_data(dir.0.clone());
    unlock(&mut harness, &password);
    harness.state_mut().open(target("alpha"), "");
    harness.state_mut().open(target("beta"), "production");
    harness.run();
    harness.get_by_label("Split down").click();
    harness.run();
    assert_eq!(remotes.borrow().len(), 2);
    harness.get_by_label("Send to alpha too").click();
    harness.run();
    assert!(harness.state().tabs[0].view.multi.ticked);
    drop(harness);

    let layout = Storage::open(&dir.0, &password).expect("open").data.layout;
    assert_eq!(layout.tabs.len(), 2);
    assert_eq!(layout.panes.len(), 3);

    let (mut harness, remotes) = workspace();
    harness.state_mut().use_data(dir.0.clone());
    unlock(&mut harness, &password);
    assert_eq!(harness.state().panes.shown(), [Some(1), Some(0)]);
    assert!(harness.state().tabs[1].production);
    assert!(harness.state().tabs.iter().all(|t| !t.view.multi.ticked));
    assert_eq!(remotes.borrow().len(), 0, "nothing connects by itself");
    // Neither Enter nor typing starts anything.
    harness.key_press(Key::Enter);
    type_text(&mut harness, "x");
    assert_eq!(remotes.borrow().len(), 0);
    assert_eq!(harness.get_all_by_label("Connect").count(), 2);
    harness.run();
    harness
        .get_all_by_label("Connect")
        .next()
        .expect("button")
        .click();
    harness.run();
    assert_eq!(remotes.borrow().len(), 1);
    assert_eq!(remotes.borrow()[0].host, "beta");
    assert_eq!(harness.get_all_by_label("Connect").count(), 1);
}
