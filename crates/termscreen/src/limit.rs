//! Bounds what a server can make the terminal keep or do with few bytes.
//!
//! The parser and the grid behind it have no limit on three things: how long a
//! title or link sequence is, how many marks sit on one cell, and how often
//! "repeat the last character" repeats it. This follows the parser just far
//! enough to cut those off, and leaves everything else as it came.

use unicode_width::UnicodeWidthChar;

/// Longest operating system command (title, link) passed on.
const COMMAND: usize = 4096;
/// Most marks in a row on one character; real text needs far fewer.
const MARKS: u8 = 16;
/// Abandons the sequence being read; the terminal does nothing else with it.
const CANCEL: u8 = 0x18;

#[derive(Clone, Copy, Default)]
enum State {
    #[default]
    Text,
    Escape,
    /// An escape with something in between; its last byte means nothing here.
    EscapeMore,
    /// A control sequence: its first number, and whether that is all of it and
    /// nothing marks it as another kind.
    Control {
        number: u16,
        more: bool,
        plain: bool,
    },
    /// A title or link, and its length so far.
    Command(usize),
    /// A string the parser does not keep.
    Ignored,
}

/// A request to forget what has scrolled away.
#[derive(Clone, Copy)]
pub enum Clear {
    /// The history of the screen in use.
    History,
    /// A full reset.
    All,
}

#[derive(Default)]
pub struct Limit {
    clear: Option<Clear>,
    state: State,
    /// A character of several bytes, as far as it has arrived.
    part: Vec<u8>,
    marks: u8,
    /// The character last shown is a mark, so repeating it would pile up.
    mark_last: bool,
}

impl Limit {
    /// Append what may go on to the parser. `columns` is the most a
    /// character is repeated.
    /// Stops after a sequence that clears, so that the caller can do the same
    /// at that point. Returns how much of `bytes` was taken.
    pub fn pass(
        &mut self,
        bytes: &[u8],
        columns: usize,
        out: &mut Vec<u8>,
    ) -> (usize, Option<Clear>) {
        for (at, &byte) in bytes.iter().enumerate() {
            self.byte(byte, columns, out);
            if let Some(clear) = self.clear.take() {
                return (at + 1, Some(clear));
            }
        }
        (bytes.len(), None)
    }

    fn byte(&mut self, byte: u8, columns: usize, out: &mut Vec<u8>) {
        if !self.part.is_empty() {
            if byte & 0xC0 == 0x80 {
                self.part.push(byte);
                self.character(out);
                return;
            }
            // Broken off: it goes on as it is and shows as one character.
            out.append(&mut self.part);
            self.shown();
        }
        // These end any sequence.
        if matches!(byte, 0x18 | 0x1A) {
            self.state = State::Text;
            out.push(byte);
            return;
        }
        if byte == 0x1B {
            self.state = State::Escape;
            out.push(byte);
            return;
        }
        match self.state {
            State::Text => match byte {
                0x00..=0x1F => {}
                0x20..=0x7F => self.shown(),
                0xC2..=0xF4 => {
                    self.part.push(byte);
                    return;
                }
                _ => self.shown(),
            },
            State::Escape => {
                if byte == b'c' {
                    self.clear = Some(Clear::All);
                }
                self.state = match byte {
                    b'[' => State::Control {
                        number: 0,
                        more: false,
                        plain: true,
                    },
                    b']' => State::Command(0),
                    b'P' | b'X' | b'^' | b'_' => State::Ignored,
                    0x20..=0x2F => State::EscapeMore,
                    0x30..=0x7E => State::Text,
                    _ => State::Escape,
                }
            }
            State::EscapeMore => {
                if matches!(byte, 0x30..=0x7E) {
                    self.state = State::Text;
                }
            }
            State::Control {
                ref mut number,
                ref mut more,
                ref mut plain,
            } => match byte {
                b'0'..=b'9' if !*more => {
                    let digit = u16::from(byte - b'0');
                    *number = number.saturating_mul(10).saturating_add(digit);
                }
                b';' | b':' => *more = true,
                0x20..=0x2F | 0x3C..=0x3F => *plain = false,
                0x40..=0x7E => {
                    let repeat = byte == b'b' && *plain;
                    let times = usize::from((*number).max(1));
                    let history = byte == b'J' && *plain && *number == 3;
                    self.state = State::Text;
                    if history {
                        self.clear = Some(Clear::History);
                    }
                    if repeat && (self.mark_last || times > columns) {
                        out.push(CANCEL);
                        if !self.mark_last {
                            out.extend_from_slice(format!("\x1b[{columns}b").as_bytes());
                        }
                        return;
                    }
                }
                _ => {}
            },
            State::Command(ref mut length) => {
                if byte == 0x07 {
                    self.state = State::Text;
                } else {
                    *length = length.saturating_add(1);
                    if *length > COMMAND {
                        return;
                    }
                }
            }
            State::Ignored => {}
        }
        out.push(byte);
    }

    /// A character of several bytes has grown; pass it on when it is whole.
    fn character(&mut self, out: &mut Vec<u8>) {
        let needed = match self.part[0] {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            _ => 4,
        };
        if self.part.len() < needed {
            return;
        }
        // Inside a sequence or string the parser does not show it.
        let text = matches!(self.state, State::Text);
        if let State::Command(length) = &mut self.state {
            *length = length.saturating_add(self.part.len());
            if *length > COMMAND {
                self.part.clear();
                return;
            }
        }
        let character = str::from_utf8(&self.part)
            .ok()
            .and_then(|part| part.chars().next());
        match character {
            // A control character, not one that is shown.
            Some('\u{80}'..='\u{9F}') => {}
            Some(c) if text && c.width() == Some(0) => {
                self.mark_last = true;
                self.marks = self.marks.saturating_add(1);
                if self.marks > MARKS {
                    self.part.clear();
                    return;
                }
            }
            _ if text => self.shown(),
            _ => {}
        }
        out.append(&mut self.part);
    }

    /// An ordinary character ends a run of marks.
    fn shown(&mut self) {
        self.marks = 0;
        self.mark_last = false;
    }
}
