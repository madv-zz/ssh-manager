//! The terminal behind a session: bytes in, a grid of styled cells out.

mod history;
mod keys;
mod limit;
mod palette;
mod select;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{CursorShape, Processor};

pub use keys::{Key, Modifiers, encode_key};
pub use palette::{DARK, LIGHT, Rgb, Theme};
pub use select::{Selecting, paste_bytes};

/// Most bytes of answers to one piece of output.
const MAX_REPLIES: usize = 4096;

/// Output handled before old lines are moved to the compact history.
const STEP: usize = 256;

/// Room in the grid for the lines of one step, so that none is lost before it
/// has been moved. Memory is only used for what is in it.
const GRID_HISTORY: usize = history::NATIVE + 10_000;

/// Collects the answers the terminal owes the other side.
#[derive(Clone, Default)]
struct Replies(Rc<RefCell<Vec<u8>>>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        // Everything else is ignored on purpose. In particular a server must
        // never read or fill the clipboard of this computer.
        if let Event::PtyWrite(text) = event {
            let mut replies = self.0.borrow_mut();
            // A server can ask without end; a program asks a few things.
            if replies.len() + text.len() <= MAX_REPLIES {
                replies.extend_from_slice(text.as_bytes());
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Size {
    columns: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.columns
    }
}

/// A piece of one row with the same style.
#[derive(Debug, Eq, PartialEq)]
pub struct Run {
    /// First column of the run.
    pub column: usize,
    /// Number of columns it covers.
    pub width: usize,
    pub text: String,
    pub foreground: Rgb,
    pub background: Rgb,
    pub underline: bool,
    pub selected: bool,
}

pub struct Terminal {
    term: Term<Replies>,
    parser: Processor,
    limit: limit::Limit,
    /// What of a chunk goes on to the parser; kept to be reused.
    passed: Vec<u8>,
    replies: Replies,
    theme: &'static Theme,
    scrollback: usize,
    past: history::History,
    /// Lines of history in the grid after the last step.
    native: usize,
    /// How many lines the view is above the newest output.
    offset: usize,
    selection: Option<select::Selected>,
    alternate: bool,
}

impl Terminal {
    pub fn new(columns: usize, rows: usize, scrollback: usize) -> Self {
        let replies = Replies::default();
        let config = Config {
            scrolling_history: GRID_HISTORY,
            ..Config::default()
        };
        let size = clamp(columns, rows);
        Self {
            term: Term::new(config, &size, replies.clone()),
            parser: Processor::new(),
            limit: limit::Limit::default(),
            passed: Vec::new(),
            replies,
            theme: &DARK,
            scrollback,
            past: history::History::default(),
            native: 0,
            offset: 0,
            selection: None,
            alternate: false,
        }
    }

    /// Keep this many lines to scroll back to. Fewer drops the oldest.
    pub fn set_scrollback(&mut self, lines: usize) {
        if lines == self.scrollback {
            return;
        }
        self.scrollback = lines;
        self.settle();
    }

    pub fn theme(&self) -> &'static Theme {
        self.theme
    }

    /// Applies to everything on screen, also what was shown before.
    pub fn set_theme(&mut self, theme: &'static Theme) {
        self.theme = theme;
    }

    /// Process output from the session. Returns what has to be sent back.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let shown = self.selected_on_screen();
        let mut rest = bytes;
        while !rest.is_empty() {
            self.passed.clear();
            let columns = self.term.columns();
            let (used, clear) = self.limit.pass(rest, columns, &mut self.passed);
            rest = &rest[used..];
            let passed = std::mem::take(&mut self.passed);
            for step in passed.chunks(STEP) {
                self.parser.advance(&mut self.term, step);
                self.settle();
            }
            self.passed = passed;
            // The other screen's own history is not the one stored here.
            if let Some(clear) = clear
                && (matches!(clear, limit::Clear::All) || !self.alternate_screen())
            {
                self.past.trim(0);
                self.selection = None;
                self.offset = 0;
            }
        }
        self.drop_changed_selection(shown);
        std::mem::take(&mut self.replies.0.borrow_mut())
    }

    /// A program may ask to hold back drawing. If it never ends that, the held
    /// output is shown after a deadline. Returns the deadline still pending.
    pub fn release_held_output(&mut self, now: Instant) -> Option<Instant> {
        let deadline = self.parser.sync_timeout().sync_timeout()?;
        if now < deadline {
            return Some(deadline);
        }
        self.parser.stop_sync(&mut self.term);
        self.settle();
        None
    }

    pub fn resize(&mut self, columns: usize, rows: usize) {
        let size = clamp(columns, rows);
        if size.columns != self.columns() {
            self.past.reflow(size.columns);
            self.selection = None;
        }
        self.term.resize(size);
        // A resize moves lines between the screen and the history.
        if !self.alternate_screen() {
            self.native = self.grid_history();
        }
        self.settle();
    }

    fn grid_history(&self) -> usize {
        self.term.total_lines() - self.term.screen_lines()
    }

    /// Move old lines to the compact history and keep within the limit.
    fn settle(&mut self) {
        let alternate = self.alternate_screen();
        if alternate != self.alternate {
            self.alternate = alternate;
            self.selection = None;
            self.offset = 0;
        }
        // The other screen has no history; the main one waits.
        if alternate {
            return;
        }
        let history = self.grid_history();
        // The view stays on the same lines while output arrives.
        if self.offset > 0 {
            self.offset += history.saturating_sub(self.native);
        }
        let keep = history::NATIVE.min(self.scrollback);
        if history > keep {
            let columns = self.columns();
            for back in (keep + 1..=history).rev() {
                let line = Line(-i32::try_from(back).unwrap_or(i32::MAX));
                let row = &self.term.grid()[line];
                let cells: Vec<Cell> = (0..columns).map(|c| row[Column(c)].clone()).collect();
                self.past.push(&cells);
            }
            let grid = self.term.grid_mut();
            grid.update_history(keep);
            grid.update_history(GRID_HISTORY);
        }
        self.native = history.min(keep);
        self.past.trim(self.scrollback - self.native);
        self.offset = self.offset.min(self.history());
    }

    /// The cells of a line, counted from the oldest one there is.
    fn cells(&self, index: usize) -> Vec<Cell> {
        let stored = self.history() - self.grid_history();
        if index < stored {
            return self.past.cells(index, self.columns());
        }
        let line = i64::try_from(index).unwrap_or(0) - i64::try_from(self.history()).unwrap_or(0);
        let row = &self.term.grid()[Line(i32::try_from(line).unwrap_or(0))];
        (0..self.columns())
            .map(|c| row[Column(c)].clone())
            .collect()
    }

    pub fn columns(&self) -> usize {
        self.term.columns()
    }

    pub fn rows(&self) -> usize {
        self.term.screen_lines()
    }

    /// Lines that can be scrolled back to.
    pub fn history(&self) -> usize {
        if self.alternate_screen() {
            0
        } else {
            self.past.len() + self.grid_history()
        }
    }

    /// The cursor as (column, row), if it should be drawn.
    pub fn cursor(&self) -> Option<(usize, usize)> {
        if self.scrolled_back() > 0 {
            return None;
        }
        let content = self.term.renderable_content();
        if content.cursor.shape == CursorShape::Hidden {
            return None;
        }
        let row = usize::try_from(content.cursor.point.line.0).ok()?;
        Some((content.cursor.point.column.0, row))
    }

    /// Arrow keys use another sequence when a full-screen program asks for it.
    pub fn application_cursor_keys(&self) -> bool {
        self.term.mode().contains(TermMode::APP_CURSOR)
    }

    /// A full-screen program, such as an editor, is showing.
    pub fn alternate_screen(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// The text of one row on screen, without trailing spaces.
    pub fn row_text(&self, row: usize) -> String {
        let text: String = self.runs(row).iter().map(|run| run.text.as_str()).collect();
        text.trim_end().to_owned()
    }

    /// One row on screen as runs of equal style.
    pub fn runs(&self, row: usize) -> Vec<Run> {
        if row >= self.rows() {
            return Vec::new();
        }
        let index = self.history() - self.offset + row;
        let selected = self.selected_cells(index);
        let mut runs: Vec<Run> = Vec::new();
        // A run stops after a character that may not be exactly one column
        // wide in the font, so that what follows stays in its own column.
        let mut closed = true;
        for (column, cell) in self.cells(index).iter().enumerate() {
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                if let Some(run) = runs.last_mut() {
                    run.width += 1;
                }
                continue;
            }
            let (foreground, background) =
                palette::resolve(cell.fg, cell.bg, cell.flags, self.theme);
            let underline = cell.flags.intersects(Flags::ALL_UNDERLINES);
            let character = if cell.flags.contains(Flags::HIDDEN) {
                ' '
            } else {
                cell.c
            };
            let simple = character.is_ascii();
            let selected = selected.contains(&column);
            match runs.last_mut() {
                Some(run)
                    if !closed
                        && simple
                        && run.foreground == foreground
                        && run.background == background
                        && run.underline == underline
                        && run.selected == selected =>
                {
                    run.text.push(character);
                    run.width += 1;
                }
                _ => runs.push(Run {
                    column,
                    width: 1,
                    text: character.to_string(),
                    foreground,
                    background,
                    underline,
                    selected,
                }),
            }
            if let Some(extra) = cell.zerowidth()
                && let Some(run) = runs.last_mut()
            {
                run.text.extend(extra);
            }
            closed = !simple || cell.zerowidth().is_some();
        }
        runs
    }
}

/// The library needs at least two columns and one row.
fn clamp(columns: usize, rows: usize) -> Size {
    Size {
        columns: columns.clamp(2, 1000),
        rows: rows.clamp(1, 1000),
    }
}
