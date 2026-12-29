//! Tabs and the host list, without a screen or a server.

use std::cell::RefCell;
use std::rc::Rc;

use egui::{Event, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::cli::Target;
use ssh_manager::session::{Event as FromSession, Session};
use ssh_manager::sidebar::{Grouping, HostEntry, Line, is_production, lines};
use ssh_manager::workspace::Workspace;
use tokio::sync::{mpsc, watch};

/// The test's end of each started session.
struct Remote {
    host: String,
    events: mpsc::Sender<FromSession>,
    typed: mpsc::UnboundedReceiver<Vec<u8>>,
}

type Remotes = Rc<RefCell<Vec<Remote>>>;

fn workspace() -> (Harness<'static, Workspace>, Remotes) {
    stepping(0.25)
}

/// With this many seconds between two frames.
fn stepping(seconds: f32) -> (Harness<'static, Workspace>, Remotes) {
    let remotes = Remotes::default();
    let made = remotes.clone();
    let workspace = Workspace::new(Box::new(move |target: &Target, _| {
        let (events_in, events) = mpsc::channel(8);
        let (input, typed) = mpsc::unbounded_channel();
        let (size, _) = watch::channel((80, 24));
        made.borrow_mut().push(Remote {
            host: target.host.clone(),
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
    let harness = Harness::builder()
        .with_size(egui::vec2(900.0, 500.0))
        .with_step_dt(seconds)
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    (harness, remotes)
}

fn target(host: &str) -> Target {
    Target {
        host: host.to_owned(),
        ..Target::default()
    }
}

fn host(name: &str, folder: &str, tag: &str, site: &str) -> HostEntry {
    HostEntry {
        name: name.to_owned(),
        address: format!("{name}.example.com"),
        folder: folder.to_owned(),
        tag: tag.to_owned(),
        site: site.to_owned(),
        sub: String::new(),
    }
}

/// 1D.2 and 1D.3
#[test]
fn searches_and_groups_a_thousand_hosts() {
    let hosts: Vec<HostEntry> = (0..1000)
        .map(|n| {
            let tag = if n % 2 == 0 { "vrp" } else { "junos" };
            host(
                &format!("sw-{n:04}"),
                "config",
                tag,
                &format!("site{}", n % 5),
            )
        })
        .collect();
    let count = |wanted: &str, grouping| {
        let shown = lines(&hosts, wanted, grouping);
        let groups = shown.iter().filter(|l| matches!(l, Line::Group(_))).count();
        (groups, shown.len() - groups)
    };
    assert_eq!(count("", Grouping::Folder), (1, 1000));
    assert_eq!(count("", Grouping::Tag), (2, 1000));
    assert_eq!(count("", Grouping::Site), (5, 1000));
    assert_eq!(count("SW-0042", Grouping::Tag), (1, 1));
    // All words, in any field.
    assert_eq!(count("junos site1", Grouping::Folder), (1, 100));
    assert_eq!(count("absent", Grouping::Tag), (0, 0));
}

/// 1D.1
#[test]
fn opens_switches_and_closes_tabs() {
    let (mut harness, remotes) = workspace();
    for name in ["a", "b", "c"] {
        harness.state_mut().open(target(name), "");
    }
    harness.run();
    assert_eq!(harness.state().active, 2);
    harness.key_press_modifiers(Modifiers::CTRL, Key::Tab);
    harness.run();
    assert_eq!(harness.state().active, 0);
    harness.key_press_modifiers(Modifiers::CTRL | Modifiers::SHIFT, Key::W);
    harness.run();
    assert_eq!(harness.state().tabs.len(), 2);
    assert_eq!(harness.state().tabs[0].title, "b");
    // The closed session is gone: its channels are closed.
    assert!(remotes.borrow()[0].events.is_closed());
    assert!(!remotes.borrow()[1].events.is_closed());
    harness.state_mut().close(99);
    assert_eq!(harness.state().tabs.len(), 2);
}

/// Keys reach only the open tab, and not while a text field is used.
#[test]
fn typing_goes_where_it_should() {
    let (mut harness, remotes) = workspace();
    harness.state_mut().open(target("a"), "");
    harness.state_mut().open(target("b"), "");
    harness.run();
    harness.run();
    harness.event(Event::Text("x".into()));
    harness.key_press(Key::Tab);
    harness.key_press(Key::Escape);
    harness.run();
    let typed: Vec<u8> = std::iter::from_fn(|| remotes.borrow_mut()[1].typed.try_recv().ok())
        .flatten()
        .collect();
    assert_eq!(typed, b"x\t\x1b");
    assert!(remotes.borrow_mut()[0].typed.try_recv().is_err());
}

/// 1D.4
#[test]
fn quick_connect_opens_a_tab_and_keeps_its_keys() {
    let (mut harness, remotes) = workspace();
    harness.state_mut().open(target("a"), "");
    harness.run();
    harness.state_mut().sidebar.quick = "admin@new.example.com".to_owned();
    harness.run();
    // The text appears more than once in the accessibility tree; the field
    // is the node that can take the keyboard.
    harness
        .get_all_by_value("admin@new.example.com")
        .next()
        .expect("field")
        .focus();
    harness.run();
    harness.event(Event::Text("!".into()));
    harness.run();
    assert!(
        remotes.borrow_mut()[0].typed.try_recv().is_err(),
        "typing in the field must not reach the session"
    );
    harness.state_mut().sidebar.quick = "admin@new.example.com".to_owned();
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(harness.state().tabs.len(), 2);
    assert_eq!(harness.state().tabs[1].title, "admin@new.example.com");
    assert_eq!(remotes.borrow()[1].host, "new.example.com");
}

/// 1D.5: Enter starts a new session, and sends nothing of its own.
#[test]
fn enter_reconnects_an_ended_tab() {
    let (mut harness, remotes) = workspace();
    harness.state_mut().open(target("a"), "");
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(remotes.borrow().len(), 1, "a live session is not restarted");
    assert_eq!(
        remotes.borrow_mut()[0].typed.try_recv().ok(),
        Some(b"\r".to_vec())
    );

    let closed = FromSession::Closed("Session ended.".to_owned());
    remotes.borrow()[0].events.try_send(closed).expect("room");
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(remotes.borrow().len(), 2);
    assert!(remotes.borrow_mut()[1].typed.try_recv().is_err());
    assert!(harness.state().tabs[0].view.status.is_empty());
}

/// The status line names the encryption, and only while the session lasts.
#[test]
fn the_status_line_shows_the_encryption() {
    let (mut harness, remotes) = workspace();
    harness.state_mut().open(target("a"), "");
    harness.run();
    let used = ssh::Negotiated {
        cipher: "aes256-gcm@openssh.com".to_owned(),
        key_exchange: "ecdh-sha2-nistp256".to_owned(),
    };
    let said = "Encryption: aes256-gcm@openssh.com (key exchange ecdh-sha2-nistp256)";
    let event = FromSession::Encrypted(used);
    remotes.borrow()[0].events.try_send(event).expect("room");
    harness.run();
    harness.get_by_label(said);

    let closed = FromSession::Closed("Session ended.".to_owned());
    remotes.borrow()[0].events.try_send(closed).expect("room");
    harness.run();
    assert!(harness.query_by_label(said).is_none());

    // A new session does not show what the old one had.
    harness.key_press(Key::Enter);
    harness.run();
    assert!(harness.state().tabs[0].view.encryption.is_none());
}

/// 1D.6
#[test]
fn production_hosts_are_marked() {
    for (tag, production) in [
        ("production", true),
        ("vrp-PROD", true),
        ("prod", true),
        ("vrp", false),
        ("nonprod", false),
        ("product", false),
    ] {
        assert_eq!(is_production(tag), production, "{tag}");
    }
    let (mut harness, _remotes) = workspace();
    harness.state_mut().open(target("core"), "production");
    harness.run();
    harness.get_by_label("PRODUCTION: core");
}

/// 1H.8
#[test]
fn a_star_puts_a_host_on_top() {
    let (mut harness, _remotes) = workspace();
    harness.state_mut().sidebar.hosts = vec![host("alpha", "f", "", ""), host("beta", "f", "", "")];
    harness.run();
    assert!(harness.query_by_label("Favourites").is_none());
    harness.get_all_by_label("☆").nth(1).expect("star").click();
    harness.run();
    harness.get_by_label("Favourites");
    assert_eq!(harness.state().sidebar.favourites, ["beta"]);
    // Once above the list and once in its folder.
    assert_eq!(harness.get_all_by_label("★").count(), 2);
}

/// What is typed while a window of the program is open stays in the program.
#[test]
fn a_program_window_keeps_the_keys_from_the_server() {
    let (mut harness, remotes) = workspace();
    harness.state_mut().open(target("a"), "");
    harness.run_steps(3);
    harness.event(egui::Event::Text("ls".to_owned()));
    harness.run_steps(3);
    assert!(
        remotes.borrow_mut()[0].typed.try_recv().is_ok(),
        "typing works"
    );
    harness
        .state_mut()
        .host_edit
        .open(&ssh_manager::imported::SavedHost::default(), true);
    harness.event(egui::Event::Text("reboot".to_owned()));
    harness.key_press(egui::Key::Enter);
    harness.run_steps(3);
    assert!(remotes.borrow_mut()[0].typed.try_recv().is_err());
}

/// Names, and the buttons that close them, stay on one row when the row wraps.
#[test]
fn a_wrapped_tab_stays_in_one_piece() {
    let (mut harness, _remotes) = workspace();
    let names: Vec<String> = (0..9).map(|n| format!("router-number-{n}")).collect();
    for name in &names {
        harness.state_mut().open(target(name), "");
    }
    harness.run_steps(5);
    harness.get_by_label("Split right").click();
    harness.run_steps(5);
    let closes: Vec<_> = harness.query_all_by_label("x").map(|n| n.rect()).collect();
    for name in &names {
        // The active name is shown elsewhere too: one of them has its x
        // right beside it.
        let beside = harness
            .query_all_by_label(name)
            .map(|n| n.rect())
            .any(|tab| {
                closes.iter().any(|close| {
                    (tab.center().y - close.center().y).abs() < 4.0
                        && (0.0..30.0).contains(&(close.left() - tab.right()))
                })
            });
        assert!(beside, "{name} is apart from its close button");
    }
    let ticks: Vec<_> = harness
        .query_all_by_role(egui::accesskit::Role::CheckBox)
        .map(|n| n.rect())
        .collect();
    for name in &names {
        let ticked = harness
            .query_all_by_label(name)
            .map(|n| n.rect())
            .any(|tab| {
                ticks.iter().any(|tick| {
                    (tab.center().y - tick.center().y).abs() < 4.0
                        && (0.0..45.0).contains(&(tab.left() - tick.right()))
                })
            });
        assert!(ticked, "{name} is apart from its tick box");
    }
    assert_eq!(closes.len(), names.len());
}

/// Nothing has to be typed to get rid of the question for a password.
#[test]
fn a_password_question_can_be_cancelled() {
    let (mut harness, remotes) = workspace();
    harness.state_mut().open(target("a"), "");
    harness.run_steps(3);
    let (answer, mut given) = tokio::sync::oneshot::channel();
    let question = FromSession::Password {
        host: "a".to_owned(),
        user: "who".to_owned(),
        answer,
    };
    remotes.borrow()[0].events.try_send(question).expect("ask");
    harness.run_steps(5);
    harness.get_by_label("Cancel").click();
    harness.run_steps(3);
    assert!(harness.query_by_label("Log in").is_none());
    // Given up, not answered with nothing.
    assert_eq!(
        given.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    );
}

/// One click on a host only marks it; the second one connects.
#[test]
fn a_host_opens_on_a_double_click() {
    let (mut harness, remotes) = stepping(0.05);
    harness.state_mut().sidebar.hosts = vec![host("box", "config", "", "")];
    harness.run_steps(3);
    let pos = harness.get_by_label("box").rect().center();
    let press = |harness: &mut Harness<'_, Workspace>| {
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
    };
    harness.event(egui::Event::PointerMoved(pos));
    press(&mut harness);
    harness.step();
    assert!(remotes.borrow().is_empty(), "one click connected");
    // Long after: two clicks of their own, not a double one.
    harness.run_steps(12);
    press(&mut harness);
    harness.step();
    assert!(remotes.borrow().is_empty(), "a slow second click connected");
    harness.run_steps(12);
    press(&mut harness);
    press(&mut harness);
    harness.step();
    assert_eq!(remotes.borrow().len(), 1);
}

/// An empty pane offers the open sessions.
#[test]
fn an_empty_pane_offers_the_sessions() {
    let (mut harness, _remotes) = workspace();
    harness.state_mut().open(target("only"), "");
    harness.run_steps(3);
    harness.get_by_label("Split right").click();
    harness.run_steps(3);
    harness.get_by_label("Show only here").click();
    harness.run_steps(3);
    // Moved, and the pane it left is gone with it.
    assert!(harness.query_by_label("Show only here").is_none());
    assert_eq!(harness.query_all_by_label("Close pane").count(), 0);
}
