use std::time::{Duration, Instant};

use termscreen::{Key, Modifiers, Rgb, Terminal, encode_key};

fn screen(terminal: &Terminal) -> Vec<String> {
    (0..terminal.rows()).map(|r| terminal.row_text(r)).collect()
}

/// 1A.2: recorded device output compared with what must be on screen.
#[test]
fn shows_text_colours_and_cursor_movement() {
    let mut terminal = Terminal::new(20, 4, 100);
    terminal.feed(b"<router>\x1b[32mUP\x1b[0m\r\nline two\r\nabcdef\x1b[3D\x1b[1;31mXY\x1b[0m");
    assert_eq!(screen(&terminal), ["<router>UP", "line two", "abcXYf", ""]);
    assert_eq!(terminal.cursor(), Some((5, 2)));

    let first = terminal.runs(0);
    assert_eq!(first[1].text, "UP");
    assert_eq!(first[1].column, 8);
    assert_eq!(first[1].foreground, Rgb(0x0d, 0xbc, 0x79));
    // Bold red is the bright red.
    assert_eq!(terminal.runs(2)[1].foreground, Rgb(0xf1, 0x4c, 0x4c));
}

#[test]
fn wide_characters_keep_later_text_in_its_column() {
    let mut terminal = Terminal::new(10, 1, 0);
    terminal.feed("a\u{4e16}b".as_bytes());
    let columns: Vec<_> = terminal
        .runs(0)
        .iter()
        .map(|r| (r.column, r.width))
        .collect();
    assert_eq!(&columns[..3], [(0, 1), (1, 2), (3, 7)]);
}

#[test]
fn answers_a_cursor_position_request() {
    let mut terminal = Terminal::new(20, 4, 0);
    assert_eq!(terminal.feed(b"ab\x1b[6n"), b"\x1b[1;3R");
    assert_eq!(terminal.feed(b"plain"), b"");
}

/// OSC 52 would let a server read or set the clipboard.
#[test]
fn ignores_clipboard_requests_from_the_server() {
    let mut terminal = Terminal::new(20, 4, 0);
    let reply = terminal.feed(b"\x1b]52;c;?\x07\x1b]52;c;aGFjaw==\x07");
    assert_eq!(reply, b"");
}

#[test]
fn keeps_no_more_scrollback_than_asked() {
    let mut terminal = Terminal::new(20, 4, 50);
    for n in 0..500 {
        terminal.feed(format!("{n}\r\n").as_bytes());
    }
    assert_eq!(terminal.history(), 50);
    assert_eq!(terminal.row_text(0), "497");
}

#[test]
fn the_scrollback_can_be_changed() {
    let mut terminal = Terminal::new(20, 4, 50);
    let lines = |terminal: &mut Terminal| {
        for n in 0..500 {
            terminal.feed(format!("{n}\r\n").as_bytes());
        }
        terminal.history()
    };
    terminal.set_scrollback(100);
    assert_eq!(lines(&mut terminal), 100);
    terminal.set_scrollback(10);
    assert_eq!(terminal.history(), 10);
    assert_eq!(terminal.row_text(0), "497");
}

#[test]
fn held_output_is_released_after_a_deadline() {
    let mut terminal = Terminal::new(20, 2, 0);
    terminal.feed(b"\x1b[?2026hheld");
    assert_eq!(terminal.row_text(0), "");
    assert!(terminal.release_held_output(Instant::now()).is_some());
    let later = Instant::now() + Duration::from_secs(5);
    assert!(terminal.release_held_output(later).is_none());
    assert_eq!(terminal.row_text(0), "held");
}

#[test]
fn survives_odd_sizes_and_rows() {
    let mut terminal = Terminal::new(0, 0, 0);
    terminal.feed(b"x\x1b[999;999Hy");
    terminal.resize(100_000, 100_000);
    terminal.resize(1, 1);
    assert!(terminal.runs(999_999).is_empty());
    assert_eq!((terminal.columns(), terminal.rows()), (2, 1));
}

#[test]
fn keys_use_the_xterm_encoding() {
    let none = Modifiers::default();
    let ctrl = Modifiers { ctrl: true, ..none };
    let shift = Modifiers {
        shift: true,
        ..none
    };
    let bytes = |key, mods, app| encode_key(key, mods, app).expect("encoded");
    assert_eq!(bytes(Key::Enter, none, false), b"\r");
    assert_eq!(bytes(Key::Backspace, none, false), b"\x7f");
    assert_eq!(bytes(Key::Control('c'), ctrl, false), [3]);
    assert_eq!(bytes(Key::Control('Z'), ctrl, false), [26]);
    assert_eq!(bytes(Key::Up, none, false), b"\x1b[A");
    assert_eq!(bytes(Key::Up, none, true), b"\x1bOA");
    assert_eq!(bytes(Key::Right, ctrl, true), b"\x1b[1;5C");
    assert_eq!(bytes(Key::Tab, shift, false), b"\x1b[Z");
    assert_eq!(bytes(Key::Function(1), none, false), b"\x1bOP");
    assert_eq!(bytes(Key::Function(5), none, false), b"\x1b[15~");
    assert_eq!(bytes(Key::Function(12), ctrl, false), b"\x1b[24;5~");
    assert_eq!(encode_key(Key::Function(13), none, false), None);
    assert_eq!(encode_key(Key::Control('1'), ctrl, false), None);
}
