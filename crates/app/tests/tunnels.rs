//! Tunnels and X11 forwarding in the window, without a server.

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh::forward::{Forward, Status};
use ssh_manager::cli::Target;
use ssh_manager::gate::Gate;
use ssh_manager::session::{Event, Session};
use ssh_manager::storage::Storage;
use ssh_manager::tunnels::{Command, Configured, Link, Running, X11State};
use ssh_manager::workspace::Workspace;
use tokio::sync::{mpsc, watch};

/// The test's end of each started session.
struct Remote {
    x11: bool,
    events: mpsc::Sender<Event>,
}

type Remotes = Rc<RefCell<Vec<Remote>>>;

/// The session's end of the tunnels.
struct Tunnelled {
    commands: mpsc::UnboundedReceiver<Command>,
    states: watch::Sender<Vec<Running>>,
}

const START: &str = "Start tunnel";

fn workspace() -> (Harness<'static, Workspace>, Remotes) {
    let remotes = Remotes::default();
    let made = remotes.clone();
    let mut workspace = Workspace::new(Box::new(move |_: &Target, extras| {
        let (events_in, events) = mpsc::channel(8);
        let (input, _) = mpsc::unbounded_channel();
        let (size, _) = watch::channel((80, 24));
        let (files, _) = mpsc::unbounded_channel();
        made.borrow_mut().push(Remote {
            x11: extras.x11,
            events: events_in,
        });
        Session {
            events,
            input,
            size,
            breaks: None,
            files: Some(files),
        }
    }));
    workspace.open(
        Target {
            host: "box".to_owned(),
            ..Target::default()
        },
        "",
    );
    let harness = Harness::builder()
        .with_size(egui::vec2(900.0, 640.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    (harness, remotes)
}

/// Let the session of the first tab report these forwards.
fn report(
    harness: &mut Harness<'_, Workspace>,
    remotes: &Remotes,
    lines: &[&str],
    x11: X11State,
) -> Tunnelled {
    let forwards: Vec<Configured> = lines
        .iter()
        .map(|line| Configured {
            line: (*line).to_owned(),
            forward: Forward::parse_local(line),
        })
        .collect();
    let (commands, received) = mpsc::unbounded_channel();
    let (states, followed) = watch::channel(vec![Running::Idle; forwards.len()]);
    let link = Link {
        forwards,
        x11,
        commands,
        states: followed,
    };
    remotes.borrow()[0]
        .events
        .try_send(Event::Tunnels(Box::new(link)))
        .expect("event");
    harness.run();
    Tunnelled {
        commands: received,
        states,
    }
}

fn click(harness: &mut Harness<'_, Workspace>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

#[test]
fn nothing_starts_until_it_is_asked_for() {
    let (mut harness, remotes) = workspace();
    let mut session = report(&mut harness, &remotes, &["8080 web:80"], X11State::Off);
    assert!(harness.query_by_label(START).is_none());
    click(&mut harness, "Tunnels");
    harness.get_by_label("local 127.0.0.1:8080 to web:80 (from the server)");
    harness.get_by_label("Not running");
    assert!(session.commands.try_recv().is_err(), "started by itself");
    click(&mut harness, START);
    let sent = session.commands.try_recv().expect("command");
    assert!(
        matches!(
            sent,
            Command::Start {
                index: 0,
                exposed_ok: false
            }
        ),
        "{sent:?}"
    );
}

#[test]
fn an_exposed_forward_needs_a_warning_and_a_yes() {
    let (mut harness, remotes) = workspace();
    let mut session = report(&mut harness, &remotes, &["*:8080 web:80"], X11State::Off);
    click(&mut harness, "Tunnels");
    harness.get_by_label("Warning: others can connect to this.");
    click(&mut harness, START);
    assert!(session.commands.try_recv().is_err(), "no question first");
    harness.get_by_label("Open a port to others?");
    harness.get_by_label(
        "Others on the network can connect to 0.0.0.0:8080 on this computer and reach web:80 through your login.",
    );
    click(&mut harness, "Cancel");
    assert!(session.commands.try_recv().is_err(), "started after cancel");
    click(&mut harness, START);
    harness.key_press(Key::Escape);
    harness.run();
    assert!(harness.query_by_label("Open to others").is_none());
    assert!(session.commands.try_recv().is_err(), "started after Escape");
    click(&mut harness, START);
    click(&mut harness, "Open to others");
    let sent = session.commands.try_recv().expect("command");
    assert!(
        matches!(
            sent,
            Command::Start {
                index: 0,
                exposed_ok: true
            }
        ),
        "{sent:?}"
    );
}

#[test]
fn a_running_tunnel_is_seen_and_can_be_stopped() {
    let (mut harness, remotes) = workspace();
    let mut session = report(&mut harness, &remotes, &["*:8080 web:80"], X11State::Off);
    assert!(harness.query_by_label("box [open tunnel]").is_none());
    let active = Running::Active {
        port: 8080,
        status: Status {
            open: 2,
            total: 5,
            ..Status::default()
        },
    };
    session.states.send(vec![active]).expect("state");
    harness.run();
    // Seen on the tab, without opening anything.
    harness.get_by_label("box [open tunnel]");
    click(&mut harness, "Tunnels");
    harness.get_by_label("Running on port 8080: 2 open, 5 in total");
    click(&mut harness, "Stop tunnel");
    assert!(matches!(session.commands.try_recv(), Ok(Command::Stop(0))));
}

#[test]
fn the_controls_end_with_the_session_and_the_tab() {
    let (mut harness, remotes) = workspace();
    let session = report(&mut harness, &remotes, &["8080 web:80"], X11State::Off);
    click(&mut harness, "Tunnels");
    remotes.borrow()[0]
        .events
        .try_send(Event::Closed("gone".to_owned()))
        .expect("event");
    harness.run();
    assert!(harness.query_by_label(START).is_none());
    assert!(harness.query_by_label("Tunnels").is_none());
    assert!(session.commands.is_closed());

    let (mut harness, remotes) = workspace();
    let session = report(&mut harness, &remotes, &["8080 web:80"], X11State::Off);
    harness.key_press_modifiers(Modifiers::CTRL | Modifiers::SHIFT, Key::W);
    harness.run();
    assert!(session.commands.is_closed(), "the tab kept its tunnels");
    assert!(remotes.borrow()[0].events.is_closed());
}

#[test]
fn x11_is_off_until_this_tab_is_connected_again_with_it() {
    let (mut harness, remotes) = workspace();
    assert!(!remotes.borrow()[0].x11);
    click(&mut harness, "Tunnels");
    harness.get_by_label("X11 forwarding: off");
    harness.get_by_label_contains("like ssh -Y");
    click(&mut harness, "Connect again with X11...");
    assert_eq!(remotes.borrow().len(), 1, "no question first");
    click(&mut harness, "Cancel");
    assert_eq!(remotes.borrow().len(), 1);
    click(&mut harness, "Connect again with X11...");
    harness.get_by_label("This ends the running shell of this tab.");
    click(&mut harness, "Connect with X11");
    assert_eq!(remotes.borrow().len(), 2);
    assert!(remotes.borrow()[1].x11);
    assert!(remotes.borrow()[0].events.is_closed(), "old session kept");

    // Not remembered: after the end, Enter connects without it.
    remotes.borrow()[1]
        .events
        .try_send(Event::Closed("gone".to_owned()))
        .expect("event");
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(remotes.borrow().len(), 3);
    assert!(!remotes.borrow()[2].x11);
}

#[test]
fn x11_that_is_on_shows_on_the_tab() {
    let (mut harness, remotes) = workspace();
    let _session = report(&mut harness, &remotes, &[], X11State::On);
    harness.get_by_label("box [X11]");
    click(&mut harness, "Tunnels");
    harness.get_by_label("X11 forwarding: on (trusted)");
    assert!(
        harness
            .query_by_label("Connect again with X11...")
            .is_none()
    );
}

#[test]
fn a_locked_vault_gives_no_control_and_drops_the_question() {
    let directory = std::env::temp_dir().join(format!("app-tunnels-{}", std::process::id()));
    let _ = fs::remove_dir_all(&directory);
    let password = format!("{:?}", &vault::new_key_file().expect("random")[..16]);
    let (mut harness, remotes) = workspace();
    let mut session = report(&mut harness, &remotes, &["*:8080 web:80"], X11State::Off);
    harness.state_mut().storage = Some(Storage::create(&directory, &password).expect("vault"));
    harness.run();
    click(&mut harness, "Tunnels");
    click(&mut harness, START);
    harness.get_by_label("Open to others");

    harness.state_mut().lock();
    harness.run();
    assert!(harness.state().gate.is_some());
    for hidden in [
        "Open to others",
        START,
        "Tunnels",
        "Connect again with X11...",
    ] {
        assert!(harness.query_by_label(hidden).is_none(), "{hidden}");
    }
    // The session goes on, as its tunnels do.
    assert!(!session.commands.is_closed());

    // Unlocking does not bring the question back.
    harness.state_mut().gate = None::<Gate>;
    harness.run();
    assert!(harness.query_by_label("Open to others").is_none());
    assert!(session.commands.try_recv().is_err());
    fs::remove_dir_all(&directory).expect("clean");
}
