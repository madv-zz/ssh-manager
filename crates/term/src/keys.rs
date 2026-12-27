//! What a key press sends to the session. Printable text is sent as it is and
//! does not pass through here.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Right,
    Left,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    /// F1 to F12.
    Function(u8),
    /// A letter or symbol pressed together with Ctrl.
    Control(char),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// The bytes for a key in the usual xterm encoding.
pub fn encode_key(key: Key, mods: Modifiers, application_cursor: bool) -> Option<Vec<u8>> {
    // xterm reports modifiers as 1 + shift + 2*alt + 4*ctrl.
    let code = 1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl);
    let cursor = |letter: char| {
        if code > 1 {
            format!("\x1b[1;{code}{letter}")
        } else if application_cursor {
            format!("\x1bO{letter}")
        } else {
            format!("\x1b[{letter}")
        }
    };
    let tilde = |number: u8| {
        if code > 1 {
            format!("\x1b[{number};{code}~")
        } else {
            format!("\x1b[{number}~")
        }
    };
    let escaped = |bytes: &str| {
        if mods.alt {
            format!("\x1b{bytes}")
        } else {
            bytes.to_owned()
        }
    };
    let text = match key {
        Key::Enter => escaped("\r"),
        Key::Tab if mods.shift => "\x1b[Z".to_owned(),
        Key::Tab => escaped("\t"),
        Key::Backspace if mods.ctrl => escaped("\x08"),
        Key::Backspace => escaped("\x7f"),
        Key::Escape => escaped("\x1b"),
        Key::Up => cursor('A'),
        Key::Down => cursor('B'),
        Key::Right => cursor('C'),
        Key::Left => cursor('D'),
        Key::Home => cursor('H'),
        Key::End => cursor('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::Function(n @ 1..=4) => {
            let letter = char::from(b'P' + n - 1);
            if code > 1 {
                format!("\x1b[1;{code}{letter}")
            } else {
                format!("\x1bO{letter}")
            }
        }
        Key::Function(n @ 5..=12) => tilde([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)]),
        Key::Function(_) => return None,
        Key::Control(c) => {
            let byte = match c.to_ascii_lowercase() {
                letter @ 'a'..='z' => letter as u8 - b'a' + 1,
                ' ' | '@' => 0,
                '[' => 27,
                '\\' => 28,
                ']' => 29,
                '^' => 30,
                '_' | '/' => 31,
                _ => return None,
            };
            escaped(&char::from(byte).to_string())
        }
    };
    Some(text.into_bytes())
}
