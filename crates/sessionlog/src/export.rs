//! Writing a log out as readable text, on request of the user only.

use std::fs::{self, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::Path;

use zeroize::Zeroizing;

use crate::{Error, LogKey, Reader, State};

/// The first line of every export, so that the program knows its own files.
pub const EXPORT_HEADER: &str = "# ssh-manager export\n";

/// Longest control string (window title and the like) that is left out.
const MAX_STRING: usize = 4096;

#[derive(Clone, Copy)]
enum Within {
    Text,
    /// After ESC.
    Escape,
    /// After ESC and an intermediate byte.
    Intermediate,
    /// A control sequence: ESC [ ...
    Sequence,
    /// OSC, DCS and the like, up to its terminator; with the length so far.
    String(usize),
}

/// Turns terminal output into plain text: no escape sequences and no control
/// characters except new line and tab, so that showing the file cannot make a
/// terminal do anything. Cursor movement is not replayed.
struct Plain {
    within: Within,
    /// The first bytes of a character that is split over two records.
    partial: Zeroizing<Vec<u8>>,
    carriage_return: bool,
}

impl Plain {
    fn new() -> Self {
        Self {
            within: Within::Text,
            partial: Zeroizing::default(),
            carriage_return: false,
        }
    }

    fn feed(&mut self, bytes: &[u8], out: &mut String) {
        let mut all = std::mem::take(&mut self.partial);
        all.extend_from_slice(bytes);
        let mut chunks = all.utf8_chunks().peekable();
        while let Some(chunk) = chunks.next() {
            for c in chunk.valid().chars() {
                self.character(c, out);
            }
            let bad = chunk.invalid();
            if bad.is_empty() {
                continue;
            }
            if chunks.peek().is_none() && incomplete(bad) {
                self.partial.extend_from_slice(bad);
            } else {
                self.character(char::REPLACEMENT_CHARACTER, out);
            }
        }
    }

    fn end(&mut self, out: &mut String) {
        if !self.partial.is_empty() {
            self.partial.clear();
            self.character(char::REPLACEMENT_CHARACTER, out);
        }
        if std::mem::take(&mut self.carriage_return) {
            out.push('\n');
        }
    }

    fn character(&mut self, c: char, out: &mut String) {
        match (self.within, c) {
            (_, '\x1b') => {
                // In a string this is the start of its terminator, ESC \.
                self.within = Within::Escape;
            }
            (_, '\x18' | '\x1a') => self.within = Within::Text,
            (Within::String(_), '\x07') => self.within = Within::Text,
            // A string that is never ended must not hide what follows.
            (Within::String(length), c) if c != '\n' && c != '\r' && length < MAX_STRING => {
                self.within = Within::String(length + 1);
            }
            (Within::String(_), _) => {
                self.within = Within::Text;
                self.text(c, out);
            }
            (Within::Escape, '[') => self.within = Within::Sequence,
            (Within::Escape, ']' | 'P' | 'X' | '^' | '_') => self.within = Within::String(0),
            (Within::Escape | Within::Intermediate, ' '..='/') => {
                self.within = Within::Intermediate;
            }
            (Within::Escape | Within::Intermediate, '0'..='~') => self.within = Within::Text,
            (Within::Sequence, ' '..='?') => {}
            (Within::Sequence, '@'..='~') => self.within = Within::Text,
            // A control character inside a sequence still works.
            (_, c) if c.is_control() => self.text(c, out),
            (_, c) => {
                self.within = Within::Text;
                self.text(c, out);
            }
        }
    }

    fn text(&mut self, c: char, out: &mut String) {
        let after_return = std::mem::replace(&mut self.carriage_return, c == '\r');
        // CR LF is one line end; a lone CR would overwrite, so keep both.
        if after_return && c != '\n' {
            out.push('\n');
        }
        // Also left out: characters that reorder or hide text on screen.
        let hidden = matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}'
            | '\u{feff}' | '\u{e0000}'..='\u{e007f}');
        if matches!(c, '\n' | '\t') || !(c.is_control() || hidden) {
            out.push(c);
        }
    }
}

/// The start of a character whose other bytes are still to come.
fn incomplete(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_err_and(|error| error.error_len().is_none())
}

/// Write the log at `log` as plain text to a new file at `to`, readable for
/// the owner only. An existing file is never replaced. There is no temporary
/// file.
///
/// Returns how the log ends; when it is not [`State::Complete`] the file holds
/// what could be read, and the user should be told.
pub fn export(log: &Path, key: &LogKey, to: &Path) -> Result<State, Error> {
    let mut reader = Reader::open(log, key)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(to)?;
    let written = write_text(&mut reader, BufWriter::new(file));
    if written.is_err() {
        // Ours, made just now: better no file than part of one.
        let _ = fs::remove_file(to);
    }
    written
}

fn write_text(reader: &mut Reader, mut to: BufWriter<fs::File>) -> Result<State, Error> {
    let mut plain = Plain::new();
    let mut text = Zeroizing::new(String::new());
    to.write_all(EXPORT_HEADER.as_bytes())?;
    while let Some((_, output)) = reader.next_output()? {
        plain.feed(&output, &mut text);
        to.write_all(text.as_bytes())?;
        text.clear();
    }
    plain.end(&mut text);
    to.write_all(text.as_bytes())?;
    to.into_inner()
        .map_err(io::IntoInnerError::into_error)?
        .sync_all()?;
    // The loop ends only when the state is known.
    reader.state().ok_or(Error::Damaged)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(pieces: &[&[u8]]) -> String {
        let mut plain = Plain::new();
        let mut out = String::new();
        for piece in pieces {
            plain.feed(piece, &mut out);
        }
        plain.end(&mut out);
        out
    }

    #[test]
    fn colours_and_other_sequences_are_left_out() {
        let input = b"\x1b[1;31mred\x1b[0m \x1b]0;title\x07a\x1b]52;c;aGk=\x1b\\b\x1b(Bc\x1bPq#1\x1b\\d\x9b";
        assert_eq!(plain(&[input]), "red abcd\u{fffd}");
    }

    #[test]
    fn controls_go_and_line_ends_stay() {
        assert_eq!(plain(&[b"a\r\nb\rc\x00\x08\x07\td\x7f\r"]), "a\nb\nc\td\n");
        // C1 controls and characters that turn text around.
        // As on screen, a C1 control in UTF-8 starts nothing.
        assert_eq!(plain(&["x\u{9b}31my\u{202e}z".as_bytes()]), "x31myz");
    }

    #[test]
    fn invisible_characters_are_left_out() {
        for c in [
            '\u{ad}',
            '\u{61c}',
            '\u{180e}',
            '\u{2060}',
            '\u{2064}',
            '\u{e0000}',
            '\u{e0041}',
            '\u{e007f}',
        ] {
            let input = format!("a{c}b");
            assert_eq!(plain(&[input.as_bytes()]), "ab", "U+{:04X}", u32::from(c));
        }
    }

    #[test]
    fn a_split_anywhere_changes_nothing() {
        let input = "caf\u{e9} \u{20ac}\x1b[32mok\x1b]0;t\x1b\\\r\nend".as_bytes();
        for at in 0..=input.len() {
            assert_eq!(
                plain(&[&input[..at], &input[at..]]),
                "caf\u{e9} \u{20ac}ok\nend",
                "{at}"
            );
        }
    }

    #[test]
    fn a_string_that_never_ends_does_not_hide_the_rest() {
        assert_eq!(plain(&[b"a\x1b]0;\r\nrm seen"]), "a\nrm seen");
        let long = [b"\x1b]".as_slice(), &[b'x'; MAX_STRING], b"seen"].concat();
        assert_eq!(plain(&[&long]), "seen");
    }
}
