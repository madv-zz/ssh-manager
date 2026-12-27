//! Scrolling, selecting, searching and pasting.

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;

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

impl Terminal {
    /// How many lines the view is above the newest output.
    pub fn scrolled_back(&self) -> usize {
        self.term.grid().display_offset()
    }

    /// Move the view; positive goes back in time.
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_to_newest(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    /// The line in the buffer shown on a row of the window.
    pub(crate) fn line_of(&self, row: usize) -> Line {
        let row = i32::try_from(row.min(self.rows())).unwrap_or(0);
        let back = i32::try_from(self.scrolled_back()).unwrap_or(0);
        Line(row - back)
    }

    fn point(&self, column: usize, row: usize) -> Point {
        let row = row.min(self.rows() - 1);
        Point::new(self.line_of(row), Column(column.min(self.columns() - 1)))
    }

    /// Start a selection at a cell of the window. `right_half` says on which
    /// half of the cell the pointer is.
    pub fn select_from(&mut self, column: usize, row: usize, right_half: bool, what: Selecting) {
        let kind = match what {
            Selecting::Characters => SelectionType::Simple,
            Selecting::Words => SelectionType::Semantic,
            Selecting::Lines => SelectionType::Lines,
        };
        let side = if right_half { Side::Right } else { Side::Left };
        self.term.selection = Some(Selection::new(kind, self.point(column, row), side));
    }

    /// Extend the selection to another cell.
    pub fn select_to(&mut self, column: usize, row: usize, right_half: bool) {
        let point = self.point(column, row);
        let side = if right_half { Side::Right } else { Side::Left };
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, side);
        }
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    /// Find text, ignoring case, going to older lines (or newer ones) from the
    /// current match. The match is selected and scrolled into view.
    pub fn search(&mut self, wanted: &str, older: bool) -> bool {
        let wanted: Vec<char> = wanted.chars().map(lower).collect();
        if wanted.is_empty() {
            return false;
        }
        let grid = self.term.grid();
        let oldest = grid.topmost_line().0;
        let newest = grid.bottommost_line().0;
        let current = self
            .term
            .selection
            .as_ref()
            .and_then(|s| s.to_range(&self.term))
            .map(|range| range.start);

        let mut found = None;
        let lines: Vec<i32> = if older {
            (oldest..=newest).rev().collect()
        } else {
            (oldest..=newest).collect()
        };
        'lines: for line in lines {
            // The characters of the line with the column each one is in.
            let cells: Vec<(usize, char)> = (0..self.columns())
                .map(|column| (column, &grid[Point::new(Line(line), Column(column))]))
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
                let start = Point::new(Line(line), Column(cells[at].0));
                let beyond = current.is_none_or(|current| {
                    if older {
                        start < current
                    } else {
                        start > current
                    }
                });
                if beyond {
                    let end = Point::new(Line(line), Column(cells[at + wanted.len() - 1].0));
                    found = Some((start, end));
                    break 'lines;
                }
            }
        }

        let Some((start, end)) = found else {
            return false;
        };
        let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
        selection.update(end, Side::Right);
        self.term.selection = Some(selection);
        self.term.scroll_to_point(start);
        true
    }

    /// The bytes to send for pasted text.
    pub fn paste(&self, text: &str) -> Vec<u8> {
        paste_bytes(text, self.term.mode().contains(TermMode::BRACKETED_PASTE))
    }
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
