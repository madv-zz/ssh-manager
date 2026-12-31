//! Old lines, stored small. A line of the terminal grid always has the full
//! width, at 24 bytes a cell; here a line is its text and a few style runs.
//! The newest [`NATIVE`] lines stay in the grid.

use std::collections::VecDeque;

use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::Color;

/// Lines of history that stay in the grid. It is more than a window is high,
/// so that a window made taller gets its lines back from there.
pub const NATIVE: usize = 200;

/// Cells in a row with the same style.
#[derive(Clone, Copy)]
struct Style {
    cells: u16,
    foreground: Color,
    background: Color,
    flags: Flags,
}

struct Row {
    text: Box<str>,
    styles: Box<[Style]>,
    /// Combining characters, by the position of their cell in `text`.
    marks: Option<Box<[(u16, char)]>>,
    /// Continues on the next row.
    wrapped: bool,
}

#[derive(Default)]
pub struct History {
    rows: VecDeque<Row>,
    /// Rows thrown away at the old end, so that a line keeps its number.
    dropped: usize,
}

impl History {
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn dropped(&self) -> usize {
        self.dropped
    }

    pub fn push(&mut self, cells: &[Cell]) {
        self.rows.push_back(encode(cells));
    }

    /// Forget all but the newest `keep` rows.
    pub fn trim(&mut self, keep: usize) {
        let gone = self.rows.len().saturating_sub(keep);
        self.rows.drain(..gone);
        self.dropped += gone;
    }

    /// The cells of a row, filled up to the width of the window.
    pub fn cells(&self, index: usize, columns: usize) -> Vec<Cell> {
        let mut cells = Vec::with_capacity(columns);
        if let Some(row) = self.rows.get(index) {
            decode(row, &mut cells);
            cells.resize(columns, Cell::default());
            if row.wrapped
                && let Some(last) = cells.last_mut()
            {
                last.flags.insert(Flags::WRAPLINE);
            }
        }
        cells
    }

    /// Break the lines again for another width.
    pub fn reflow(&mut self, columns: usize) {
        let old = std::mem::take(&mut self.rows);
        let mut line: Vec<Cell> = Vec::new();
        let mut old = old.into_iter().peekable();
        while let Some(row) = old.next() {
            decode(&row, &mut line);
            // The last row may go on in the grid.
            if row.wrapped && old.peek().is_some() {
                continue;
            }
            self.split(&mut line, columns, row.wrapped);
        }
    }

    fn split(&mut self, line: &mut Vec<Cell>, columns: usize, goes_on: bool) {
        // The gap left where a wide character did not fit is made anew.
        line.retain(|cell| !cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER));
        for cell in line.iter_mut() {
            cell.flags.remove(Flags::WRAPLINE);
        }
        let mut start = 0;
        loop {
            let mut end = (start + columns).min(line.len());
            let gap = end < line.len() && line[end - 1].flags.contains(Flags::WIDE_CHAR);
            end -= usize::from(gap);
            let last = end == line.len();
            let mut cells = line[start..end].to_vec();
            if gap {
                let mut spacer = Cell::default();
                spacer.flags.insert(Flags::LEADING_WIDE_CHAR_SPACER);
                cells.push(spacer);
            }
            if (!last || goes_on)
                && let Some(cell) = cells.last_mut()
            {
                cell.flags.insert(Flags::WRAPLINE);
            }
            self.rows.push_back(encode(&cells));
            if last {
                break;
            }
            start = end;
        }
        line.clear();
    }
}

fn blank(cell: &Cell) -> bool {
    let plain = Cell::default();
    cell.c == ' '
        && cell.fg == plain.fg
        && cell.bg == plain.bg
        && cell.flags.is_empty()
        && cell.zerowidth().is_none()
}

fn encode(cells: &[Cell]) -> Row {
    let wrapped = cells
        .last()
        .is_some_and(|cell| cell.flags.contains(Flags::WRAPLINE));
    // A blank end of a line takes no room.
    let used = if wrapped {
        cells.len()
    } else {
        cells.iter().rposition(|c| !blank(c)).map_or(0, |at| at + 1)
    };
    let mut text = String::with_capacity(used);
    let mut styles: Vec<Style> = Vec::new();
    let mut marks = Vec::new();
    let mut position = 0u16;
    for cell in &cells[..used] {
        // The second half of a wide character follows from the first.
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        text.push(cell.c);
        for &mark in cell.zerowidth().into_iter().flatten() {
            marks.push((position, mark));
        }
        position = position.saturating_add(1);
        let flags = cell.flags.difference(Flags::WRAPLINE);
        match styles.last_mut() {
            Some(style)
                if style.foreground == cell.fg
                    && style.background == cell.bg
                    && style.flags == flags =>
            {
                style.cells = style.cells.saturating_add(1);
            }
            _ => styles.push(Style {
                cells: 1,
                foreground: cell.fg,
                background: cell.bg,
                flags,
            }),
        }
    }
    Row {
        text: text.into_boxed_str(),
        styles: styles.into_boxed_slice(),
        marks: (!marks.is_empty()).then(|| marks.into_boxed_slice()),
        wrapped,
    }
}

/// Append the cells of a row.
fn decode(row: &Row, cells: &mut Vec<Cell>) {
    let mut styles = row.styles.iter();
    let mut style: Option<Style> = None;
    let mut marks = row.marks.iter().flat_map(|m| m.iter()).peekable();
    for (position, c) in row.text.chars().enumerate() {
        if style.is_none_or(|s| s.cells == 0) {
            style = styles.next().copied();
        }
        let Some(style) = &mut style else { break };
        style.cells -= 1;
        let mut cell = Cell {
            c,
            fg: style.foreground,
            bg: style.background,
            flags: style.flags,
            ..Cell::default()
        };
        while let Some(&(_, mark)) = marks.next_if(|&&(at, _)| usize::from(at) == position) {
            cell.push_zerowidth(mark);
        }
        let wide = cell.flags.contains(Flags::WIDE_CHAR);
        cells.push(cell);
        if wide {
            cells.push(Cell {
                fg: style.foreground,
                bg: style.background,
                flags: Flags::WIDE_CHAR_SPACER,
                ..Cell::default()
            });
        }
    }
}
