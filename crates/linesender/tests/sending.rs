use std::time::{Duration, Instant};

use linesender::{LineSender, Pace, State, Stopped, Vendor};

const TIMEOUT: Duration = Duration::from_secs(10);
const PROMPT: Pace = Pace::Prompt { timeout: TIMEOUT };

fn sender(block: &str, vendor: Vendor) -> (LineSender, Instant) {
    let now = Instant::now();
    (LineSender::new(block, vendor, PROMPT, now), now)
}

fn text(bytes: Option<Vec<u8>>) -> Option<String> {
    bytes.map(|b| String::from_utf8(b).expect("utf-8"))
}

/// 1E.1
#[test]
fn sends_line_by_line_after_a_delay() {
    let now = Instant::now();
    let delay = Duration::from_millis(200);
    let mut send = LineSender::new("a\r\n\nb\x1b[A\n", Vendor::Other, Pace::Delay(delay), now);
    assert_eq!(send.total(), 3);
    assert_eq!(text(send.tick(now)), Some("a\r".into()));
    assert_eq!(send.deadline(), Some(now + delay));
    assert_eq!(send.tick(now + delay / 2), None);
    assert_eq!(text(send.tick(now + delay)), Some("\r".into()));
    // Control characters in a line are removed.
    assert_eq!(text(send.tick(now + delay * 2)), Some("b[A\r".into()));
    assert_eq!(send.tick(now + delay * 3), None);
    assert_eq!(*send.state(), State::Done);
    assert_eq!(
        LineSender::new("", Vendor::Other, PROMPT, now).state(),
        &State::Done
    );
}

/// 1E.2: the prompt of each kind of device, and what is not a prompt.
#[test]
fn recognises_the_prompts() {
    let prompts: [(Vendor, &[&str], &[&str]); 6] = [
        (
            Vendor::Huawei,
            &["<sw1>", "[sw1]", "[~sw1-GigabitEthernet0/0/1]", "[*sw1]"],
            &["[Y/N]:", "Info: done >", "sw1#"],
        ),
        (
            Vendor::H3c,
            &["<core>", "[core-vlan10]"],
            &["% Wrong parameter [x]"],
        ),
        (
            Vendor::Cisco,
            &["router#", "router>", "router(config-if)#"],
            &["## progress ##", "<a b>"],
        ),
        (
            Vendor::Juniper,
            &["admin@mx> ", "admin@mx# ", "root@mx% "],
            &["mx>", "load complete >"],
        ),
        (
            Vendor::Linux,
            &["me@box:~$ ", "root@box:/etc# ", "$ "],
            &["cost: 5$", "# comment"],
        ),
        (
            Vendor::Other,
            &["x>", "x#", "x$ ", "[x]"],
            &["", "working..."],
        ),
    ];
    for (vendor, yes, no) in prompts {
        for line in yes {
            assert!(vendor.is_prompt(line), "{vendor:?} {line:?}");
        }
        for line in no {
            assert!(!vendor.is_prompt(line), "{vendor:?} {line:?}");
        }
    }
    assert_eq!(Vendor::from_tag("huawei-vrp"), Vendor::Huawei);
    assert_eq!(Vendor::from_tag("junos-prod"), Vendor::Juniper);
    assert_eq!(Vendor::from_tag(""), Vendor::Other);
}

#[test]
fn waits_for_the_new_prompt_not_the_old_one() {
    let (mut send, now) = sender("system-view\nquit", Vendor::Huawei);
    // What is on screen before the first line does not count.
    send.output(b"<sw1>");
    assert_eq!(text(send.tick(now)), Some("system-view\r".into()));
    // The echo arrives in pieces; no line has ended yet.
    send.output(b"<sw1>");
    assert_eq!(send.tick(now), None);
    send.output(b"system-view\r\nEnter system view.\r\n\x1b[1m[sw1]\x1b[0m");
    assert_eq!(text(send.tick(now)), Some("quit\r".into()));
    send.output(b"quit\r\n<sw1>");
    assert_eq!(send.tick(now), None);
    assert_eq!(*send.state(), State::Done);
    assert_eq!((send.sent(), send.total()), (2, 2));
}

/// 1E.3: every reason to stop, and then silence.
#[test]
fn stops_on_errors_questions_timeouts_and_loss() {
    let cases: [(Vendor, &[u8], Stopped); 6] = [
        (
            Vendor::Huawei,
            b"x\r\n     ^\r\nError: Unrecognized command found.\r\n<sw1>",
            Stopped::Error("Error: Unrecognized command found.".into()),
        ),
        (
            Vendor::Cisco,
            b"x\r\n% Invalid input detected\r\nr#",
            Stopped::Error("% Invalid input detected".into()),
        ),
        (
            Vendor::Juniper,
            b"x\r\nsyntax error, expecting <command>.\r\na@mx> ",
            Stopped::Error("syntax error, expecting <command>.".into()),
        ),
        (
            Vendor::Linux,
            b"x\r\nbash: x: command not found\r\n$ ",
            Stopped::Error("bash: x: command not found".into()),
        ),
        (
            Vendor::Huawei,
            b"reboot\r\nContinue? [Y/N]:",
            Stopped::Question("Continue? [Y/N]:".into()),
        ),
        (
            Vendor::Linux,
            b"sudo x\r\n[sudo] password:",
            Stopped::Question("[sudo] password:".into()),
        ),
    ];
    for (vendor, output, why) in cases {
        let (mut send, now) = sender("x\nsecond", vendor);
        send.tick(now).expect("first line");
        send.output(output);
        assert_eq!(send.tick(now), None, "{why:?}");
        assert_eq!(*send.state(), State::Stopped(why));
        send.output(b"\r\n<sw1>");
        assert_eq!(send.tick(now + TIMEOUT * 2), None);
    }

    let (mut send, now) = sender("x\ny", Vendor::Huawei);
    send.tick(now).expect("line");
    assert_eq!(send.tick(now + TIMEOUT), None);
    assert_eq!(*send.state(), State::Stopped(Stopped::NoPrompt));

    let (mut send, now) = sender("x\ny", Vendor::Huawei);
    send.tick(now).expect("line");
    send.disconnected();
    assert_eq!(send.tick(now), None);
    assert_eq!(*send.state(), State::Stopped(Stopped::Disconnected));
}

/// An error that arrives with a fixed delay still stops the next line.
#[test]
fn an_error_stops_delayed_sending_too() {
    let now = Instant::now();
    let delay = Duration::from_millis(100);
    let mut send = LineSender::new("a\nb", Vendor::Huawei, Pace::Delay(delay), now);
    send.tick(now).expect("a");
    send.output(b"Error: no\r\n");
    assert_eq!(send.tick(now + delay), None);
    assert!(send.finished());
}

/// 1E.4: after cancel not a byte; pause holds and resume continues.
#[test]
fn pause_and_cancel() {
    let (mut send, now) = sender("a\nb\nc", Vendor::Cisco);
    send.pause();
    assert_eq!(send.tick(now), None);
    send.resume(now);
    assert_eq!(text(send.tick(now)), Some("a\r".into()));
    send.pause();
    send.output(b"a\r\nr#");
    assert_eq!(send.tick(now), None);
    send.resume(now);
    assert_eq!(text(send.tick(now)), Some("b\r".into()));
    send.cancel();
    send.output(b"b\r\nr#");
    send.resume(now);
    assert_eq!(send.tick(now + TIMEOUT), None);
    assert_eq!(*send.state(), State::Stopped(Stopped::Cancelled));
    assert_eq!(send.deadline(), None);
}

/// A pager is paged through, and the next line waits for the prompt.
#[test]
fn a_pager_is_told_to_go_on() {
    let (mut send, now) = sender("dis cur\ndis this", Vendor::Huawei);
    send.tick(now).expect("first line");
    send.output(b"dis cur\r\n#\r\n  ---- More ----");
    assert_eq!(text(send.tick(now)), Some(" ".into()));
    assert_eq!(send.tick(now), None);
    send.output(b"\x1b[42D    \x1b[42D#\r\n  ---- More ----");
    assert_eq!(text(send.tick(now)), Some(" ".into()));
    send.output(b"\x1b[42D    \x1b[42D<sw1>");
    assert_eq!(text(send.tick(now)), Some("dis this\r".into()));

    // Paused: the pager is left to the user.
    let (mut send, now) = sender("x\ny", Vendor::Huawei);
    send.tick(now).expect("line");
    send.output(b"x\r\n  ---- More ----");
    send.pause();
    assert_eq!(send.tick(now), None);
}

#[test]
fn a_title_that_never_ends_hides_nothing() {
    let (mut send, now) = sender("system-view\nquit", Vendor::Huawei);
    assert_eq!(text(send.tick(now)), Some("system-view\r".into()));
    send.output(b"\x1b]0;broken\nError: wrong command\n");
    assert!(matches!(send.state(), State::Stopped(Stopped::Error(_))));
}
