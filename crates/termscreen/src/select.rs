//! Scrolling, selecting, searching and pasting.

use std::ops::Range;

use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{SEMANTIC_ESCAPE_CHARS, TermMode};

use crate::Terminal;

/// What a drag selects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Selecting {
    Characters,
    /// Double click.
    Words,
    /// Triple click.
    Lines,
}

/// A place in the text: a line, numbered from the first one ever stored, and
/// the border before a column. Lines keep their number while output arrives.
type Place = (usize, usize);

#[derive(Clone, Copy)]
pub(crate) struct Selected {
    what: Selecting,
    /// The cell and the half of it where the drag started and where it is.
    from: (usize, usize, bool),
    to: (usize, usize, bool),
}

impl Terminal {
    /// How many lines the view is above the newest output.
    pub fn scrolled_back(&self) -> usize {
        self.offset
    }

    /// Move the view; positive goes back in time.
    pub fn scroll(&mut self, lines: i32) {
        let lines = isize::try_from(lines).unwrap_or(0);
        self.offset = self.offset.saturating_add_signed(lines).min(self.history());
    }

    pub fn scroll_to_newest(&mut self) {
        self.offset = 0;
    }

    fn place(&self, column: usize, row: usize, right_half: bool) -> (usize, usize, bool) {
        let row = row.min(self.rows() - 1);
        let line = self.past.dropped() + self.history() - self.offset + row;
        (line, column.min(self.columns() - 1), right_half)
    }

    /// Start a selection at a cell of the window. `right_half` says on which
    /// half of the cell the pointer is.
    pub fn select_from(&mut self, column: usize, row: usize, right_half: bool, what: Selecting) {
        let from = self.place(column, row, right_half);
        self.selection = Some(Selected {
            what,
            from,
            to: from,
        });
    }

    /// Extend the selection to another cell.
    pub fn select_to(&mut self, column: usize, row: usize, right_half: bool) {
        let to = self.place(column, row, right_half);
        if let Some(selection) = &mut self.selection {
            selection.to = to;
        }
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// The number of the oldest line and of the one after the newest.
    fn lines(&self) -> Range<usize> {
        let first = self.past.dropped();
        first..first + self.history() + self.rows()
    }

    fn line(&self, number: usize) -> Vec<Cell> {
        self.cells(number - self.past.dropped())
    }

    fn wraps(&self, number: usize) -> bool {
        self.line(number)
            .last()
            .is_some_and(|c| c.flags.contains(Flags::WRAPLINE))
    }

    /// Where the selection starts and ends.
    fn span(&self) -> Option<(Place, Place)> {
        let selection = self.selection?;
        let mut a = selection.from;
        let mut b = selection.to;
        if b < a {
            std::mem::swap(&mut a, &mut b);
        }
        let lines = self.lines();
        if b.0 < lines.start || a.0 >= lines.end {
            return None;
        }
        // A window made smaller may have dropped the lines at the bottom.
        if b.0 >= lines.end {
            b = (lines.end - 1, self.columns() - 1, true);
        }
        let (start, end) = match selection.what {
            Selecting::Characters => ((a.0, a.1 + usize::from(a.2)), (b.0, b.1 + usize::from(b.2))),
            Selecting::Words => (self.word_start(a.0, a.1), self.word_end(b.0, b.1)),
            Selecting::Lines => {
                let mut first = a.0.max(lines.start);
                while first > lines.start && self.wraps(first - 1) {
                    first -= 1;
                }
                let mut last = b.0.min(lines.end - 1);
                while last + 1 < lines.end && self.wraps(last) {
                    last += 1;
                }
                ((first, 0), (last, self.columns()))
            }
        };
        // A part that fell out of the history is gone.
        let start = start.max((lines.start, 0));
        (start < end).then_some((start, end))
    }

    fn word_start(&self, mut line: usize, mut column: usize) -> Place {
        let mut cells = self.line(line.max(self.past.dropped()));
        line = line.max(self.past.dropped());
        if separates(&cells, column) {
            return (line, column);
        }
        loop {
            if column > 0 {
                if separates(&cells, column - 1) {
                    return (line, column);
                }
                column -= 1;
            } else if line > self.lines().start && self.wraps(line - 1) {
                cells = self.line(line - 1);
                if separates(&cells, cells.len() - 1) {
                    return (line, column);
                }
                line -= 1;
                column = cells.len() - 1;
            } else {
                return (line, column);
            }
        }
    }

    /// The border after the last column of the word.
    fn word_end(&self, mut line: usize, mut column: usize) -> Place {
        let mut cells = self.line(line);
        if separates(&cells, column) {
            return (line, column + 1);
        }
        loop {
            if column + 1 < cells.len() {
                if separates(&cells, column + 1) {
                    return (line, column + 1);
                }
                column += 1;
            } else if line + 1 < self.lines().end && self.wraps(line) {
                let next = self.line(line + 1);
                if separates(&next, 0) {
                    return (line, column + 1);
                }
                (cells, line, column) = (next, line + 1, 0);
            } else {
                return (line, column + 1);
            }
        }
    }

    /// The selected columns of a line of the view's numbering.
    pub(crate) fn selected_cells(&self, index: usize) -> Range<usize> {
        let line = self.past.dropped() + index;
        match self.span() {
            Some((start, end)) if start.0 <= line && line <= end.0 => {
                let from = if line == start.0 { start.1 } else { 0 };
                let to = if line == end.0 { end.1 } else { self.columns() };
                from..to
            }
            _ => 0..0,
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.span()?;
        let mut text = self.text_between(start, end);
        if text.ends_with('\n') {
            text.pop();
        }
        if self.selection?.what == Selecting::Lines {
            text.push('\n');
        }
        Some(text).filter(|text| !text.is_empty())
    }

    fn text_between(&self, start: Place, end: Place) -> String {
        let mut text = String::new();
        for line in start.0..=end.0.min(self.lines().end - 1) {
            let cells = self.line(line);
            let mut from = if line == start.0 { start.1 } else { 0 };
            let to = if line == end.0 { end.1 } else { cells.len() };
            let wrapped = cells
                .last()
                .is_some_and(|c| c.flags.contains(Flags::WRAPLINE));
            let length = if wrapped {
                cells.len()
            } else {
                cells
                    .iter()
                    .rposition(|c| c.c != ' ' || c.zerowidth().is_some())
                    .map_or(0, |at| at + 1)
            };
            // A wide character is taken whole.
            if cells
                .get(from)
                .is_some_and(|c| c.flags.contains(Flags::WIDE_CHAR_SPACER))
            {
                from -= 1;
            }
            let mut tab = false;
            for (column, cell) in cells.iter().enumerate().take(to.min(length)).skip(from) {
                // A tab is followed by blanks up to the next stop.
                if tab && column % 8 != 0 && cell.c == ' ' {
                    continue;
                }
                tab = cell.c == '\t';
                let spacer = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
                if !cell.flags.intersects(spacer) {
                    text.push(cell.c);
                    text.extend(cell.zerowidth().into_iter().flatten());
                }
            }
            if to >= cells.len() && !wrapped {
                text.push('\n');
            }
        }
        text
    }

    /// The selected text of the lines a program can still change, with where
    /// they are.
    pub(crate) fn selected_on_screen(&self) -> Option<(Place, Place, String)> {
        let (start, end) = self.span()?;
        let screen = self.past.dropped() + self.history();
        let start = start.max((screen, 0));
        (start < end).then(|| (start, end, self.text_between(start, end)))
    }

    /// A selection goes away when what it shows is written over.
    pub(crate) fn drop_changed_selection(&mut self, shown: Option<(Place, Place, String)>) {
        if let Some((start, end, text)) = shown
            && self.selection.is_some()
            && (start.0 < self.lines().start || self.text_between(start, end) != text)
        {
            self.selection = None;
        }
    }

    /// Find text, ignoring case, going to older lines (or newer ones) from the
    /// current match. The match is selected and scrolled into view.
    pub fn search(&mut self, wanted: &str, older: bool) -> bool {
        let wanted: Vec<char> = wanted.chars().map(lower).collect();
        if wanted.is_empty() {
            return false;
        }
        let current = self.span().map(|(start, _)| start);
        let mut lines: Vec<usize> = self.lines().collect();
        if older {
            lines.reverse();
        }
        let mut found = None;
        'lines: for line in lines {
            // The characters of the line with the column each one is in.
            let cells: Vec<(usize, char)> = self
                .line(line)
                .iter()
                .enumerate()
                .filter(|(_, cell)| !cell.flags.contains(Flags::WIDE_CHAR_SPACER))
                .map(|(column, cell)| (column, lower(cell.c)))
                .collect();
            let mut starts: Vec<usize> = (0..cells.len().saturating_sub(wanted.len() - 1))
                .filter(|&at| {
                    cells[at..at + wanted.len()]
                        .iter()
                        .map(|&(_, c)| c)
                        .eq(wanted.iter().copied())
                })
                .collect();
            if older {
                starts.reverse();
            }
            for at in starts {
                let start = (line, cells[at].0);
                let beyond = current.is_none_or(|current| {
                    if older {
                        start < current
                    } else {
                        start > current
                    }
                });
                if beyond {
                    found = Some((start, cells[at + wanted.len() - 1].0));
                    break 'lines;
                }
            }
        }

        let Some(((line, column), last)) = found else {
            return false;
        };
        self.selection = Some(Selected {
            what: Selecting::Characters,
            from: (line, column, false),
            to: (line, last, true),
        });
        // Bring the line into view.
        let index = line - self.past.dropped();
        let top = self.history() - self.offset;
        if index < top {
            self.offset = self.history() - index;
        } else if index >= top + self.rows() {
            self.offset = (self.history() + self.rows() - 1).saturating_sub(index);
        }
        true
    }

    /// The bytes to send for pasted text.
    pub fn paste(&self, text: &str) -> Vec<u8> {
        paste_bytes(text, self.term.mode().contains(TermMode::BRACKETED_PASTE))
    }
}

/// Whether a column ends a word.
fn separates(cells: &[Cell], column: usize) -> bool {
    cells.get(column).is_none_or(|cell| {
        !cell.flags.contains(Flags::WIDE_CHAR_SPACER) && SEMANTIC_ESCAPE_CHARS.contains(cell.c)
    })
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Pasted text must not be able to do more than typing text: line ends become
/// Enter and other control characters are dropped, so that nothing in the
/// clipboard can end a bracketed paste or act as a key.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let clean: String = text
        .replace("\r\n", "\n")
        .chars()
        .map(|c| if c == '\n' { '\r' } else { c })
        .filter(|&c| c == '\r' || c == '\t' || !c.is_control())
        .collect();
    if bracketed {
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        clean.into_bytes()
    }
}
