//! From window events to the bytes for the session.

use egui::{Event, Key, Modifiers};
use termscreen::{Key as TermKey, encode_key};

/// The bytes to send for these events. `held` are the modifiers held now, for
/// events that do not carry their own.
pub fn to_bytes(events: &[Event], held: Modifiers, application_cursor: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for event in events {
        match event {
            Event::Text(text) => {
                // Alt sends ESC first. Ctrl with Alt is AltGr, which types
                // ordinary characters.
                if held.alt && !held.ctrl {
                    out.push(0x1b);
                }
                out.extend_from_slice(text.as_bytes());
            }
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                let mods = termscreen::Modifiers {
                    shift: modifiers.shift,
                    alt: modifiers.alt,
                    ctrl: modifiers.ctrl,
                };
                let bytes = special(*key)
                    .or_else(|| control(*key, *modifiers))
                    .and_then(|key| encode_key(key, mods, application_cursor));
                out.extend(bytes.unwrap_or_default());
            }
            // The window library turns Ctrl+C, X and V into clipboard events.
            // In a terminal they are ordinary control characters; copying and
            // pasting get their own keys.
            Event::Copy if !held.shift => out.push(0x03),
            // With Shift, Copy and Paste are what they say; see `window`.
            Event::Cut if !held.shift => out.push(0x18),
            Event::Paste(_) if !held.shift => out.push(0x16),
            _ => {}
        }
    }
    out
}

fn special(key: Key) -> Option<TermKey> {
    Some(match key {
        Key::Enter => TermKey::Enter,
        Key::Tab => TermKey::Tab,
        Key::Backspace => TermKey::Backspace,
        Key::Escape => TermKey::Escape,
        Key::ArrowUp => TermKey::Up,
        Key::ArrowDown => TermKey::Down,
        Key::ArrowLeft => TermKey::Left,
        Key::ArrowRight => TermKey::Right,
        Key::Home => TermKey::Home,
        Key::End => TermKey::End,
        Key::PageUp => TermKey::PageUp,
        Key::PageDown => TermKey::PageDown,
        Key::Insert => TermKey::Insert,
        Key::Delete => TermKey::Delete,
        Key::F1 => TermKey::Function(1),
        Key::F2 => TermKey::Function(2),
        Key::F3 => TermKey::Function(3),
        Key::F4 => TermKey::Function(4),
        Key::F5 => TermKey::Function(5),
        Key::F6 => TermKey::Function(6),
        Key::F7 => TermKey::Function(7),
        Key::F8 => TermKey::Function(8),
        Key::F9 => TermKey::Function(9),
        Key::F10 => TermKey::Function(10),
        Key::F11 => TermKey::Function(11),
        Key::F12 => TermKey::Function(12),
        _ => return None,
    })
}

fn control(key: Key, modifiers: Modifiers) -> Option<TermKey> {
    if !modifiers.ctrl || modifiers.alt {
        return None;
    }
    // Ctrl+Shift with a letter is for shortcuts of this program.
    if modifiers.shift && key.name().len() == 1 && key.name().as_bytes()[0].is_ascii_alphabetic() {
        return None;
    }
    let character = match key {
        Key::Space => ' ',
        Key::OpenBracket => '[',
        Key::Backslash => '\\',
        Key::CloseBracket => ']',
        Key::Minus => '_',
        Key::Slash => '/',
        // Letters are named by their one-letter name.
        other => {
            let mut name = other.name().chars();
            match (name.next(), name.next()) {
                (Some(letter), None) if letter.is_ascii_alphabetic() => letter,
                _ => return None,
            }
        }
    };
    Some(TermKey::Control(character))
}
