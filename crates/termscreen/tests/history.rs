//! Old lines are stored apart from the grid; this shows that they behave as
//! the newer ones do.

use termscreen::{Selecting, Terminal};

const LINES: usize = 1000;

/// Far more lines than stay in the grid.
fn filled(columns: usize, scrollback: usize) -> Terminal {
    let mut terminal = Terminal::new(columns, 3, scrollback);
    for n in 0..LINES {
        terminal.feed(format!("\x1b[31mline\x1b[0m {n:04} wi界de e\u{301}\r\n").as_bytes());
    }
    terminal
}

fn top(terminal: &mut Terminal) -> String {
    terminal.scroll(1_000_000);
    terminal.row_text(0)
}

#[test]
fn old_lines_keep_text_colour_and_wide_characters() {
    let mut terminal = filled(40, 10_000);
    assert_eq!(terminal.history(), LINES - 2);
    assert_eq!(top(&mut terminal), "line 0000 wi界de e\u{301}");
    let runs = terminal.runs(0);
    assert_eq!(runs[0].text, "line");
    assert_ne!(runs[0].foreground, runs[1].foreground);
    let wide = runs.iter().find(|r| r.text == "界").unwrap();
    assert_eq!((wide.column, wide.width), (12, 2));
}

#[test]
fn selecting_copying_and_searching_reach_old_lines() {
    let mut terminal = filled(40, 10_000);
    assert!(terminal.search("0007", true));
    assert_eq!(terminal.selected_text().as_deref(), Some("0007"));
    assert!(terminal.row_text(0).starts_with("line 0007"));
    terminal.select_from(13, 0, false, Selecting::Words);
    assert_eq!(terminal.selected_text().as_deref(), Some("wi界de"));
    terminal.select_from(0, 0, false, Selecting::Characters);
    terminal.select_to(8, 1, true);
    assert_eq!(
        terminal.selected_text().as_deref(),
        Some("line 0007 wi界de e\u{301}\nline 0008")
    );
    // New output moves neither the view nor the selection.
    for _ in 0..500 {
        terminal.feed(b"more\r\n");
    }
    assert!(terminal.row_text(0).starts_with("line 0007"));
    assert!(terminal.selected_text().unwrap().ends_with("line 0008"));
}

#[test]
fn the_limit_counts_both_stores() {
    for scrollback in [0, 50, 200, 201, 700] {
        let mut terminal = filled(40, scrollback);
        assert_eq!(terminal.history(), scrollback, "{scrollback}");
        let oldest = LINES - 2 - scrollback;
        assert!(top(&mut terminal).starts_with(&format!("line {oldest:04}")));
    }
    let mut terminal = filled(40, 700);
    terminal.set_scrollback(10);
    assert_eq!(terminal.history(), 10);
}

#[test]
fn another_width_breaks_old_lines_again() {
    let mut terminal = filled(40, 10_000);
    terminal.resize(13, 3);
    assert_eq!(top(&mut terminal), "line 0000 wi");
    assert_eq!(terminal.row_text(1), "界de e\u{301}");
    terminal.select_from(0, 0, false, Selecting::Lines);
    assert_eq!(
        terminal.selected_text().as_deref(),
        Some("line 0000 wi界de e\u{301}\n")
    );
    terminal.resize(40, 3);
    assert_eq!(top(&mut terminal), "line 0000 wi界de e\u{301}");
    assert_eq!(terminal.row_text(1), "line 0001 wi界de e\u{301}");
    assert_eq!(terminal.history(), LINES - 2);
}

#[test]
fn clearing_and_the_other_screen() {
    let mut terminal = filled(40, 10_000);
    // A full-screen program has no history and leaves it alone.
    terminal.feed(b"\x1b[?1049h");
    assert_eq!(terminal.history(), 0);
    terminal.feed(b"\x1b[?1049l");
    assert_eq!(terminal.history(), LINES - 2);
    terminal.feed(b"\x1b[3J");
    assert_eq!(terminal.history(), 0);
    let mut terminal = filled(40, 10_000);
    terminal.feed(b"\x1bc");
    assert_eq!(terminal.history(), 0);
}

#[test]
fn resizing_under_a_full_screen_program_keeps_the_history() {
    let mut terminal = filled(40, 10_000);
    terminal.feed(b"\x1b[?1049h");
    terminal.resize(60, 30);
    terminal.feed(b"\x1b[?1049l");
    assert_eq!(top(&mut terminal), "line 0000 wi界de e\u{301}");
}

#[test]
fn clearing_works_after_a_window_made_much_taller() {
    let mut terminal = filled(40, 10_000);
    // More rows than lines stay in the grid.
    terminal.resize(40, 500);
    terminal.feed(b"\x1b[3J");
    assert_eq!(terminal.history(), 0);
}

#[test]
fn a_selection_below_a_smaller_window_is_no_problem() {
    for what in [Selecting::Characters, Selecting::Words, Selecting::Lines] {
        let mut terminal = Terminal::new(40, 30, 100);
        terminal.feed(b"one\r\ntwo");
        // From a row that goes away to one that stays.
        terminal.select_from(5, 29, true, what);
        terminal.resize(40, 3);
        terminal.select_to(0, 0, false);
        let _ = terminal.selected_text();
        let _ = terminal.runs(0);
        terminal.feed(b"three");
        terminal.search("o", true);
    }
}
