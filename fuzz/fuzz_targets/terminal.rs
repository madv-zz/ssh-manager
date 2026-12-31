//! Whatever a server sends, then what the user may do with the screen.
#![no_main]

use libfuzzer_sys::fuzz_target;
use termscreen::{Selecting, Terminal};

fuzz_target!(|data: &[u8]| {
    let [columns, rows, column, row, rest @ ..] = data else {
        return;
    };
    let mut terminal = Terminal::new(usize::from(*columns), usize::from(*rows % 60), 400);
    let (first, second) = rest.split_at(rest.len() / 2);
    // Enough lines that the oldest are stored apart.
    if column % 4 == 0 {
        terminal.feed(&b"\xe7\x95\x8ca\r\n".repeat(250));
    }
    terminal.feed(first);
    terminal.select_from(usize::from(*column), usize::from(*row), column % 2 == 0, Selecting::Words);
    terminal.scroll(i32::from(*row) - 100);
    terminal.resize(usize::from(*row), usize::from(*column % 60));
    terminal.feed(second);
    terminal.select_to(usize::from(*row), usize::from(*column), row % 2 == 0);
    let _ = terminal.selected_text();
    terminal.resize(usize::from(*columns), usize::from(*rows));
    terminal.scroll(1000);
    let wanted = String::from_utf8_lossy(&first[..first.len().min(3)]);
    terminal.search(&wanted, column % 2 == 0);
    for line in 0..terminal.rows() {
        let _ = terminal.runs(line);
    }
    let _ = terminal.cursor();
    let _ = terminal.paste(&String::from_utf8_lossy(second));
});
