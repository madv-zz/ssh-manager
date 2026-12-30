//! Sending to several sessions at once, without a screen or a server.

use std::cell::RefCell;
use std::rc::Rc;

use egui::{Event, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use ssh_manager::cli::Target;
use ssh_manager::session::{Event as FromSession, Session};
use ssh_manager::workspace::Workspace;
use tokio::sync::{mpsc, watch};

struct Remote {
    events: mpsc::Sender<FromSession>,
    typed: mpsc::UnboundedReceiver<Vec<u8>>,
}

type Remotes = Rc<RefCell<Vec<Remote>>>;

fn workspace(hosts: &[(&str, &str)]) -> (Harness<'static, Workspace>, Remotes) {
    let remotes = Remotes::default();
    let made = remotes.clone();
    let workspace = Workspace::new(Box::new(move |_: &Target, _| {
        let (events_in, events) = mpsc::channel(8);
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
    (harness, remotes)
}

fn typed(remotes: &Remotes, index: usize) -> Vec<u8> {
    std::iter::from_fn(|| remotes.borrow_mut()[index].typed.try_recv().ok())
        .flatten()
        .collect()
}

fn click(harness: &mut Harness<'static, Workspace>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

fn type_text(harness: &mut Harness<'static, Workspace>, text: &str) {
    harness.event(Event::Text(text.into()));
    harness.run();
}

fn says(remotes: &Remotes, index: usize, text: &str) {
    let output = FromSession::Output(text.as_bytes().to_vec());
    remotes.borrow()[index]
        .events
        .try_send(output)
        .expect("room");
}

/// 4D.1 and 4D.2
#[test]
fn typing_goes_to_ticked_sessions_only() {
    let (mut harness, remotes) = workspace(&[("alpha", ""), ("beta", ""), ("gamma", "")]);
    // Off by default.
    type_text(&mut harness, "a");
    assert_eq!(typed(&remotes, 2), b"a");
    assert!(typed(&remotes, 0).is_empty() && typed(&remotes, 1).is_empty());

    click(&mut harness, "Send to gamma too");
    click(&mut harness, "Send to alpha too");
    harness.get_by_label("Typing goes to 2 sessions: alpha, gamma");
    type_text(&mut harness, "b");
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(typed(&remotes, 0), b"b\r");
    assert_eq!(typed(&remotes, 2), b"b\r");
    assert!(typed(&remotes, 1).is_empty());

    // In a tab that is not ticked, typing stays there.
    click(&mut harness, "beta");
    type_text(&mut harness, "c");
    assert_eq!(typed(&remotes, 1), b"c");
    assert!(typed(&remotes, 0).is_empty() && typed(&remotes, 2).is_empty());

    // An ended session drops out, and comes back unticked.
    click(&mut harness, "gamma");
    let closed = FromSession::Closed("over".to_owned());
    remotes.borrow()[0].events.try_send(closed).expect("room");
    harness.run();
    type_text(&mut harness, "d");
    assert_eq!(typed(&remotes, 2), b"d");
    assert!(typed(&remotes, 0).is_empty());
    assert!(!harness.state().tabs[0].view.multi.ticked);
}

/// 4D.4: production is named and confirmed before anything reaches it.
#[test]
fn production_hosts_are_confirmed_by_name() {
    let (mut harness, remotes) = workspace(&[("core", "production"), ("lab", "")]);
    click(&mut harness, "Send to core too");
    click(&mut harness, "Send to lab too");
    harness.get_by_label("Send to several hosts?");
    type_text(&mut harness, "x");
    assert!(typed(&remotes, 0).is_empty() && typed(&remotes, 1).is_empty());
    click(&mut harness, "Cancel");
    type_text(&mut harness, "y");
    assert_eq!(typed(&remotes, 1), b"y");
    assert!(typed(&remotes, 0).is_empty());

    click(&mut harness, "Send to core too");
    click(&mut harness, "Send to lab too");
    click(&mut harness, "Send to these hosts");
    type_text(&mut harness, "z");
    assert_eq!(typed(&remotes, 0), b"z");
    assert_eq!(typed(&remotes, 1), b"z");
}

/// 4D.4: several lines are confirmed with the host names.
#[test]
fn pasting_several_lines_names_the_hosts() {
    let (mut harness, remotes) = workspace(&[("alpha", ""), ("beta", "")]);
    click(&mut harness, "Send to alpha too");
    click(&mut harness, "Send to beta too");
    harness.event(Event::Paste("one\ntwo".into()));
    harness.input_mut().modifiers = Modifiers::SHIFT;
    harness.run();
    harness.input_mut().modifiers = Modifiers::NONE;
    harness.get_by_label("This goes to each of: alpha, beta");
    assert!(typed(&remotes, 0).is_empty() && typed(&remotes, 1).is_empty());
    click(&mut harness, "Paste");
    assert_eq!(typed(&remotes, 0), b"one\rtwo");
    assert_eq!(typed(&remotes, 1), b"one\rtwo");
}

/// 4D.3: each session waits for its own prompt; an error stops only that one.
#[test]
fn lines_wait_per_session_and_an_error_stops_one() {
    let (mut harness, remotes) = workspace(&[("alpha", "vrp"), ("beta", "vrp")]);
    click(&mut harness, "Send to alpha too");
    click(&mut harness, "Send to beta too");
    harness.state_mut().tabs[1]
        .view
        .lines
        .load("display one\ndisplay two\n");
    harness.run();
    // The new panel takes one more frame to get its height.
    harness.run();
    click(&mut harness, "Send all");
    // Nothing before the yes.
    assert!(typed(&remotes, 0).is_empty() && typed(&remotes, 1).is_empty());
    harness.get_by_label("2 lines will be sent to each of these hosts:");
    click(&mut harness, "Send to these hosts");
    assert_eq!(typed(&remotes, 0), b"display one\r");
    assert_eq!(typed(&remotes, 1), b"display one\r");

    // Only alpha answers: only alpha goes on.
    says(&remotes, 0, "display one\r\nok\r\n<sw1>");
    harness.run_steps(3);
    assert_eq!(typed(&remotes, 0), b"display two\r");
    assert!(typed(&remotes, 1).is_empty());

    // An error stops beta and leaves alpha running.
    says(&remotes, 1, "display one\r\nError: wrong\r\n<sw2>");
    harness.run_steps(3);
    assert!(typed(&remotes, 1).is_empty());
    assert!(harness.state().tabs[0].view.lines.running());
    assert!(!harness.state().tabs[1].view.lines.running());
}

/// A session that got further than the one that leads is not sent lines twice.
#[test]
fn sending_the_rest_skips_what_a_follower_already_got() {
    let (mut harness, remotes) = workspace(&[("alpha", "vrp"), ("beta", "vrp")]);
    click(&mut harness, "Send to alpha too");
    click(&mut harness, "Send to beta too");
    harness.state_mut().tabs[1]
        .view
        .lines
        .load("display one\ndisplay two\n");
    harness.run();
    harness.run();
    click(&mut harness, "Send all");
    click(&mut harness, "Send to these hosts");
    assert_eq!(typed(&remotes, 0), b"display one\r");
    assert_eq!(typed(&remotes, 1), b"display one\r");
    says(&remotes, 0, "display one\r\nok\r\n<sw1>");
    says(&remotes, 1, "display one\r\nError: wrong\r\n<sw2>");
    harness.run_steps(3);
    assert_eq!(typed(&remotes, 0), b"display two\r");
    says(&remotes, 0, "display two\r\nok\r\n<sw1>");
    harness.run_steps(3);

    // Beta leads the rest: alpha already had it.
    click(&mut harness, "Send all");
    click(&mut harness, "Send to these hosts");
    assert_eq!(typed(&remotes, 1), b"display two\r");
    assert_eq!(typed(&remotes, 0), b"");
}

/// The send bar goes where typing would.
#[test]
fn the_send_bar_sends_to_the_ticked_sessions() {
    let (mut harness, remotes) = workspace(&[("alpha", ""), ("beta", "")]);
    click(&mut harness, "Send to alpha too");
    click(&mut harness, "Send to beta too");
    let bar = "Type a line and press Enter: sent to this tab and the ticked ones";
    click(&mut harness, bar);
    type_text(&mut harness, "show version");
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(typed(&remotes, 0), b"show version\r");
    assert_eq!(typed(&remotes, 1), b"show version\r");
}

/// A new session is in another context: nothing counts as sent there.
#[test]
fn a_new_session_has_been_sent_nothing() {
    let (mut harness, remotes) = workspace(&[("alpha", "")]);
    let lines = &mut harness.state_mut().tabs[0].view.lines;
    lines.load("system-view\nquit\n");
    harness.run();
    harness.run();
    harness.key_press_modifiers(Modifiers::CTRL, Key::Enter);
    harness.run();
    assert_eq!(typed(&remotes, 0), b"system-view\r");
    let closed = FromSession::Closed("over".to_owned());
    remotes.borrow()[0].events.try_send(closed).expect("room");
    harness.run();
    // Until then, what went to the old session still shows.
    harness.get_by_label("Line 1 was sent");
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(remotes.borrow().len(), 2);
    let lines = &harness.state().tabs[0].view.lines;
    assert_eq!(lines.rest(), "system-view\nquit\n");
    assert_eq!(lines.next, 0);
}

const BAR: &str = "Type a line and press Enter: sent to this tab and the ticked ones";

/// Typing by hand and sending lines do not mix, also from the send bar.
#[test]
fn the_send_bar_pauses_a_running_block() {
    let (mut harness, remotes) = workspace(&[("alpha", "vrp")]);
    let lines = &mut harness.state_mut().tabs[0].view.lines;
    lines.load("display one\ndisplay two\n");
    harness.run();
    harness.run();
    click(&mut harness, "Send all");
    assert_eq!(typed(&remotes, 0), b"display one\r");
    click(&mut harness, BAR);
    type_text(&mut harness, "quit");
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(typed(&remotes, 0), b"quit\r");
    says(&remotes, 0, "display one\r\nok\r\n<sw1>");
    harness.run_steps(3);
    assert_eq!(typed(&remotes, 0), b"");
    let state = harness.state().tabs[0].view.lines.state();
    assert_eq!(state, Some(&linesender::State::Paused));
}

/// With an empty pane in front nothing on screen says where a line would go.
#[test]
fn an_empty_pane_takes_nothing_from_the_bars() {
    let (mut harness, remotes) = workspace(&[("core", "production")]);
    let hint = |harness: &Harness<'static, Workspace>| {
        let field = harness.get_by_label(BAR);
        field.accesskit_node().placeholder().map(str::to_owned)
    };
    let named = format!("PRODUCTION: core. {BAR}");
    assert_eq!(hint(&harness), Some(named));
    click(&mut harness, "Split right");
    assert!(harness.state().panes.focused_empty());
    assert_eq!(hint(&harness), Some("No session".to_owned()));
    click(&mut harness, BAR);
    type_text(&mut harness, "reload");
    harness.key_press(Key::Enter);
    harness.run();
    assert!(typed(&remotes, 0).is_empty());
}

/// Ctrl+Enter belongs to the panel only where the keys are meant for it.
#[test]
fn ctrl_enter_in_the_send_bar_sends_no_panel_line() {
    let (mut harness, remotes) = workspace(&[("alpha", "")]);
    harness.state_mut().tabs[0].view.lines.load("reload\n");
    harness.run();
    harness.run();
    click(&mut harness, BAR);
    harness.key_press_modifiers(Modifiers::CTRL, Key::Enter);
    harness.run();
    assert!(typed(&remotes, 0).is_empty());
    // In the panel itself it does.
    harness
        .get_by_role(egui::accesskit::Role::MultilineTextInput)
        .click();
    harness.run();
    // The click put the cursor, and so the next line, at the end.
    harness.state_mut().tabs[0].view.lines.next = 0;
    harness.key_press_modifiers(Modifiers::CTRL, Key::Enter);
    harness.run();
    assert_eq!(typed(&remotes, 0), b"reload\r");
}

/// A host ticked in the same frame as the Enter is not yet confirmed.
#[test]
fn a_line_from_the_bar_waits_for_the_confirmation() {
    let (mut harness, remotes) = workspace(&[("alpha", ""), ("beta", ""), ("core", "production")]);
    click(&mut harness, "alpha");
    click(&mut harness, "Send to alpha too");
    click(&mut harness, "Send to beta too");
    click(&mut harness, BAR);
    type_text(&mut harness, "reload");
    let at = harness.get_by_label("Send to core too").rect().center();
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let enter = Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let events = [enter, Event::PointerMoved(at), button(true), button(false)];
    harness.input_mut().events.extend(events);
    harness.run();
    harness.get_by_label("Send to several hosts?");
    assert_eq!(typed(&remotes, 0), b"reload\r");
    assert!(typed(&remotes, 1).is_empty() && typed(&remotes, 2).is_empty());
}

/// A pager takes the first key, so a line from the bar leaves it first.
#[test]
fn a_line_to_a_session_in_a_pager_leaves_it_first() {
    let (mut harness, remotes) = workspace(&[("alpha", ""), ("beta", ""), ("gamma", "")]);
    click(&mut harness, "Send to alpha too");
    click(&mut harness, "Send to beta too");
    click(&mut harness, "Send to gamma too");
    says(&remotes, 0, "line\r\n  ---- More ----");
    says(&remotes, 2, "line\r\n --More-- ");
    harness.run();
    let bar = "Type a line and press Enter: sent to this tab and the ticked ones";
    click(&mut harness, bar);
    type_text(&mut harness, "dis ver");
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(typed(&remotes, 0), b"qdis ver\r");
    assert_eq!(typed(&remotes, 2), b"qdis ver\r");
    // This one is not in a pager.
    assert_eq!(typed(&remotes, 1), b"dis ver\r");
}
