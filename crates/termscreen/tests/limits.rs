//! A server cannot make the terminal keep or do much with few bytes.

use termscreen::Terminal;

fn text(terminal: &Terminal) -> String {
    (0..terminal.rows())
        .flat_map(|row| terminal.runs(row))
        .map(|run| run.text)
        .collect::<String>()
}

fn marks(terminal: &Terminal) -> usize {
    text(terminal).chars().filter(|&c| c == '\u{301}').count()
}

#[test]
fn marks_do_not_pile_up_on_a_cell() {
    let mut terminal = Terminal::new(80, 4, 10);
    terminal.feed("a\u{301}".as_bytes());
    for _ in 0..100 {
        terminal.feed(b"\x1b[65535b");
        terminal.feed("\u{301}".repeat(100).as_bytes());
    }
    assert!(marks(&terminal) <= 16, "{}", marks(&terminal));
    // The next character has room for its own.
    terminal.feed("e\u{301}".as_bytes());
    assert!(text(&terminal).contains("e\u{301}"));
}

#[test]
fn a_character_is_repeated_at_most_a_line() {
    let mut terminal = Terminal::new(10, 4, 100);
    for _ in 0..1000 {
        terminal.feed(b"x\x1b[65535b");
    }
    // Eleven per round, nothing like 65536.
    assert!(terminal.history() <= 100);
    let mut terminal = Terminal::new(10, 4, 100);
    terminal.feed(b"-\x1b[4b|");
    assert!(text(&terminal).starts_with("-----|"), "{}", text(&terminal));
    // Text inside an ignored string is not the character that is repeated.
    let mut terminal = Terminal::new(80, 4, 10);
    terminal.feed("a\u{301}\x1bPz\x1b\\\x1b[65535b".as_bytes());
    assert_eq!(marks(&terminal), 1);
}

#[test]
fn an_endless_title_is_cut_off_and_the_rest_still_shows() {
    let mut terminal = Terminal::new(80, 4, 10);
    terminal.feed(b"\x1b]0;");
    for _ in 0..1000 {
        terminal.feed(&[b'A'; 1000]);
    }
    terminal.feed(b"\x07after");
    assert!(text(&terminal).starts_with("after"));
    terminal.feed("\x1b]8;;http://example.test\x1b\\link\x1b]8;;\x1b\\ café".as_bytes());
    assert!(text(&terminal).contains("link café"), "{}", text(&terminal));
}

#[test]
fn a_flood_of_questions_gets_a_bounded_answer() {
    let mut terminal = Terminal::new(80, 4, 10);
    let answers = terminal.feed(&b"\x1b[6n".repeat(10_000));
    assert!(!answers.is_empty() && answers.len() <= 4096);
    assert_eq!(terminal.feed(b"\x1b[6n"), b"\x1b[1;1R");
}
