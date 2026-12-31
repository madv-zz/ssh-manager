//! Hosts from different sources that have the same name.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::cli::Target;
use ssh_manager::session::Session;
use ssh_manager::sidebar::HostEntry;
use ssh_manager::workspace::Workspace;
use tokio::sync::{mpsc, watch};

type Opened = Rc<RefCell<Vec<String>>>;

/// An own host and a NetBox host, both called `web1`.
fn workspace() -> (Harness<'static, Workspace>, Opened) {
    let opened = Opened::default();
    let made = opened.clone();
    let mut workspace = Workspace::new(Box::new(move |target: &Target, _| {
        made.borrow_mut().push(target.host.clone());
        let (_, events) = mpsc::channel(8);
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
    workspace.sidebar.set_configured(vec![HostEntry {
        name: "web1".to_owned(),
        address: "192.0.2.1".to_owned(),
        folder: "config".to_owned(),
        ..HostEntry::default()
    }]);
    workspace.sidebar.set_netbox(&[(
        "netbox",
        vec![sync::Host {
            id: "netbox:device:1".to_owned(),
            name: "web1".to_owned(),
            address: "192.0.2.7".to_owned(),
            port: 22,
            tags: vec!["production".to_owned()],
            ..sync::Host::default()
        }],
    )]);
    let harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 600.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    (harness, opened)
}

/// Click the `nth` thing with this label, from the top.
fn click(harness: &mut Harness<'_, Workspace>, label: &str, nth: usize) {
    harness
        .get_all_by_label(label)
        .nth(nth)
        .expect("such a row")
        .focus();
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
}

const OWN: &str = "web1 (192.0.2.1)";
const NETBOX: &str = "web1 (192.0.2.7)";

#[test]
fn recent_leads_to_the_host_that_was_used() {
    let (mut harness, opened) = workspace();
    harness.run();
    click(&mut harness, NETBOX, 0);
    assert_eq!(*opened.borrow(), ["192.0.2.7"]);
    harness.state_mut().close(0);
    harness.run();
    // Recent shows both, each with its address: the first row is under it.
    assert_eq!(harness.get_all_by_label(NETBOX).count(), 2);
    assert_eq!(harness.get_all_by_label(OWN).count(), 2);
    click(&mut harness, NETBOX, 0);
    assert_eq!(*opened.borrow(), ["192.0.2.7", "192.0.2.7"]);
}

#[test]
fn a_favourite_does_not_hide_the_other_host_of_that_name() {
    let (mut harness, opened) = workspace();
    harness.run();
    // The star of the NetBox row, below the own one.
    click(&mut harness, "\u{2606}", 1);
    assert_eq!(harness.get_all_by_label(NETBOX).count(), 2);
    click(&mut harness, NETBOX, 0);
    assert_eq!(*opened.borrow(), ["192.0.2.7"]);
}
