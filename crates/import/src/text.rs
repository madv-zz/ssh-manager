//! Turning untrusted bytes into text and text into checked values.

use crate::{Error, MAX_FILE, Reason};

const MAX_NAME: usize = 200;
const MAX_HOST: usize = 253;
const MAX_USER: usize = 128;
const MAX_PATH: usize = 1024;
const MAX_LINE_NAME: usize = 64;

/// What Windows-1252 has where Latin-1 has control characters.
const HIGH: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

/// The file as text. These programs write UTF-16 with a mark, UTF-8 or the
/// Windows code page.
pub(crate) fn decode_file(bytes: &[u8]) -> Result<String, Error> {
    if bytes.len() > MAX_FILE {
        return Err(Error::TooLarge);
    }
    Ok(match bytes {
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => decode(rest),
        _ => decode(bytes),
    })
}

/// UTF-8, or else Windows-1252.
pub(crate) fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes
            .iter()
            .map(|&b| match b {
                0x80..=0x9f => HIGH[usize::from(b - 0x80)],
                _ => char::from(b),
            })
            .collect(),
    }
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|&pair| unit(pair));
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// Characters that are invisible, or hide, reorder or imitate the text around
/// them: with them a name can look like another one.
pub fn invisible(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}'
            | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e0fff}')
}

/// A name for on screen: never refused, only cleaned and cut.
pub(crate) fn name(text: &str) -> String {
    let clean: String = text.chars().filter(|&c| !invisible(c)).collect();
    clean.trim().chars().take(MAX_NAME).collect()
}

/// Folder parts separated by `\` or `/`, joined with `/`.
pub(crate) fn folder(text: &str) -> String {
    let parts: Vec<String> = text
        .split(['\\', '/'])
        .map(name)
        .filter(|part| !part.is_empty() && part != "." && part != "..")
        .collect();
    parts.join("/").chars().take(MAX_PATH).collect()
}

fn too_long(text: &str, max: usize) -> bool {
    text.chars().nth(max).is_some()
}

/// A host name or address. Only characters these can have, and no leading
/// `-`, which a command line would read as an option.
pub(crate) fn host(text: &str) -> Result<String, Reason> {
    let text = text.trim();
    let fits = |c: char| c.is_alphanumeric() || ".-_:[]%".contains(c);
    if text.is_empty()
        || text.starts_with('-')
        || too_long(text, MAX_HOST)
        || !text.chars().all(fits)
    {
        return Err(Reason::Invalid);
    }
    Ok(text.to_owned())
}

pub(crate) fn user(text: &str) -> Result<Option<String>, Reason> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.starts_with('-') || too_long(text, MAX_USER) || text.chars().any(invisible) {
        return Err(Reason::Invalid);
    }
    Ok(Some(text.to_owned()))
}

/// A serial line such as `COM3` or `/dev/ttyUSB0`. No `\`, so that it cannot
/// be a path to another computer.
pub(crate) fn serial_line(text: &str) -> Result<String, Reason> {
    let text = text.trim();
    let fits = |c: char| c.is_ascii_alphanumeric() || "/._-:".contains(c);
    if text.is_empty() || too_long(text, MAX_LINE_NAME) || !text.chars().all(fits) {
        return Err(Reason::Invalid);
    }
    Ok(text.to_owned())
}

/// The key reference, and whether one was there but could not be used.
pub(crate) fn key(text: &str) -> (Option<String>, bool) {
    let text = text.trim();
    if text.is_empty() {
        (None, false)
    } else if too_long(text, MAX_PATH) || text.chars().any(invisible) {
        (None, true)
    } else {
        (Some(text.to_owned()), false)
    }
}

/// A port as written. Empty or absent means the usual one of the protocol.
pub(crate) fn port(text: &str) -> Result<Option<u16>, Reason> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse() {
        Ok(0) | Err(_) => Err(Reason::Invalid),
        Ok(port) => Ok(Some(port)),
    }
}
