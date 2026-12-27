use termscreen::{Selecting, Terminal, paste_bytes};

fn filled() -> Terminal {
    let mut terminal = Terminal::new(20, 3, 100);
    for n in 0..10 {
        terminal.feed(format!("line {n} Error-{n}\r\n").as_bytes());
    }
    terminal.feed(b"last one");
    terminal
}

/// 1B.1
#[test]
fn selects_characters_words_and_lines() {
    let mut terminal = filled();
    terminal.select_from(0, 2, false, Selecting::Characters);
    terminal.select_to(3, 2, true);
    assert_eq!(terminal.selected_text().as_deref(), Some("last"));
    assert!(terminal.runs(2)[0].selected);
    assert_eq!(terminal.runs(2)[0].text, "last");

    terminal.select_from(6, 2, false, Selecting::Words);
    assert_eq!(terminal.selected_text().as_deref(), Some("one"));

    terminal.select_from(6, 0, false, Selecting::Lines);
    assert_eq!(
        terminal.selected_text().as_deref(),
        Some("line 8 Error-8\n")
    );

    terminal.clear_selection();
    assert_eq!(terminal.selected_text(), None);
    // Outside the window stays inside the window.
    terminal.select_from(999, 999, true, Selecting::Characters);
    terminal.select_to(0, 0, false);
    assert!(terminal.selected_text().is_some());
}

/// 1B.3
#[test]
fn scrolls_back_within_the_history() {
    let mut terminal = filled();
    terminal.scroll(2);
    assert_eq!(terminal.row_text(0), "line 6 Error-6");
    assert_eq!(terminal.cursor(), None);
    terminal.scroll(1000);
    assert_eq!(terminal.row_text(0), "line 0 Error-0");
    terminal.scroll_to_newest();
    assert_eq!(terminal.row_text(2), "last one");
    assert!(terminal.cursor().is_some());
}

/// 1B.4
#[test]
fn searches_older_and_newer_ignoring_case() {
    let mut terminal = filled();
    assert!(terminal.search("ERROR", true));
    assert_eq!(terminal.selected_text().as_deref(), Some("Error"));
    assert!(terminal.row_text(1).contains("Error-9"));
    assert!(terminal.search("error", true));
    assert!(terminal.row_text(0).contains("Error-8"));
    for _ in 0..8 {
        assert!(terminal.search("error", true));
    }
    assert_eq!(terminal.row_text(0), "line 0 Error-0");
    assert!(!terminal.search("error", true), "nothing older");
    assert!(terminal.search("error", false));
    assert!(terminal.scrolled_back() > 0);
    assert!(!terminal.search("absent", true));
    assert!(!terminal.search("", true));
    assert!(!terminal.search("a text longer than any line of this terminal", true));
}

/// 1B.2: clipboard content cannot press keys or leave a bracketed paste.
#[test]
fn pasted_text_is_only_text() {
    assert_eq!(paste_bytes("a\r\nb\nc\td", false), b"a\rb\rc\td");
    assert_eq!(paste_bytes("x\x1b[201~\x03reload", false), b"x[201~reload");
    assert_eq!(
        paste_bytes("x\x1b[201~y", true),
        b"\x1b[200~x[201~y\x1b[201~"
    );
    let mut terminal = Terminal::new(20, 3, 0);
    assert_eq!(terminal.paste("a"), b"a");
    terminal.feed(b"\x1b[?2004h");
    assert_eq!(terminal.paste("a"), b"\x1b[200~a\x1b[201~");
}
