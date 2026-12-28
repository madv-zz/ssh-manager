//! Keys of the window as PC scan codes (set 1) for Remote Desktop.

use egui::Key as K;
use rdp::Key;

const fn plain(code: u8) -> Option<Key> {
    Some(Key {
        code,
        extended: false,
    })
}

const fn extended(code: u8) -> Option<Key> {
    Some(Key {
        code,
        extended: true,
    })
}

pub const CONTROL: Key = Key {
    code: 0x1d,
    extended: false,
};
pub const SHIFT: Key = Key {
    code: 0x2a,
    extended: false,
};
pub const ALT: Key = Key {
    code: 0x38,
    extended: false,
};
pub const DELETE: Key = Key {
    code: 0x53,
    extended: true,
};

/// The key types a character, which arrives as text in the user's own layout.
pub fn types_text(key: K) -> bool {
    matches!(
        scancode(key),
        Some(Key {
            code: 0x02..=0x0d | 0x10..=0x1b | 0x1e..=0x29 | 0x2b..=0x35 | 0x39,
            extended: false,
        })
    )
}

pub fn scancode(key: K) -> Option<Key> {
    match key {
        K::Escape => plain(0x01),
        K::Num1 => plain(0x02),
        K::Num2 => plain(0x03),
        K::Num3 => plain(0x04),
        K::Num4 => plain(0x05),
        K::Num5 => plain(0x06),
        K::Num6 => plain(0x07),
        K::Num7 => plain(0x08),
        K::Num8 => plain(0x09),
        K::Num9 => plain(0x0a),
        K::Num0 => plain(0x0b),
        K::Minus => plain(0x0c),
        K::Equals | K::Plus => plain(0x0d),
        K::Backspace => plain(0x0e),
        K::Tab => plain(0x0f),
        K::Q => plain(0x10),
        K::W => plain(0x11),
        K::E => plain(0x12),
        K::R => plain(0x13),
        K::T => plain(0x14),
        K::Y => plain(0x15),
        K::U => plain(0x16),
        K::I => plain(0x17),
        K::O => plain(0x18),
        K::P => plain(0x19),
        K::OpenBracket | K::OpenCurlyBracket => plain(0x1a),
        K::CloseBracket | K::CloseCurlyBracket => plain(0x1b),
        K::Enter => plain(0x1c),
        K::A => plain(0x1e),
        K::S => plain(0x1f),
        K::D => plain(0x20),
        K::F => plain(0x21),
        K::G => plain(0x22),
        K::H => plain(0x23),
        K::J => plain(0x24),
        K::K => plain(0x25),
        K::L => plain(0x26),
        K::Semicolon | K::Colon => plain(0x27),
        K::Quote => plain(0x28),
        K::Backtick => plain(0x29),
        K::Backslash | K::Pipe => plain(0x2b),
        K::Z => plain(0x2c),
        K::X => plain(0x2d),
        K::C => plain(0x2e),
        K::V => plain(0x2f),
        K::B => plain(0x30),
        K::N => plain(0x31),
        K::M => plain(0x32),
        K::Comma => plain(0x33),
        K::Period => plain(0x34),
        K::Slash | K::Questionmark => plain(0x35),
        K::Space => plain(0x39),
        K::F1 => plain(0x3b),
        K::F2 => plain(0x3c),
        K::F3 => plain(0x3d),
        K::F4 => plain(0x3e),
        K::F5 => plain(0x3f),
        K::F6 => plain(0x40),
        K::F7 => plain(0x41),
        K::F8 => plain(0x42),
        K::F9 => plain(0x43),
        K::F10 => plain(0x44),
        K::F11 => plain(0x57),
        K::F12 => plain(0x58),
        K::Home => extended(0x47),
        K::ArrowUp => extended(0x48),
        K::PageUp => extended(0x49),
        K::ArrowLeft => extended(0x4b),
        K::ArrowRight => extended(0x4d),
        K::End => extended(0x4f),
        K::ArrowDown => extended(0x50),
        K::PageDown => extended(0x51),
        K::Insert => extended(0x52),
        K::Delete => Some(DELETE),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_come_as_text_and_the_rest_as_keys() {
        assert!(types_text(K::A) && types_text(K::Num7) && types_text(K::Space));
        for key in [K::Enter, K::Tab, K::Escape, K::Backspace, K::ArrowUp] {
            assert!(!types_text(key), "{key:?}");
            assert!(scancode(key).is_some(), "{key:?}");
        }
    }
}
