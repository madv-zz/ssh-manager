//! Keys as X11 keysyms, and mouse buttons, as VNC sends them.

pub const BACKSPACE: u32 = 0xff08;
pub const TAB: u32 = 0xff09;
pub const RETURN: u32 = 0xff0d;
pub const ESCAPE: u32 = 0xff1b;
pub const HOME: u32 = 0xff50;
pub const LEFT: u32 = 0xff51;
pub const UP: u32 = 0xff52;
pub const RIGHT: u32 = 0xff53;
pub const DOWN: u32 = 0xff54;
pub const PAGE_UP: u32 = 0xff55;
pub const PAGE_DOWN: u32 = 0xff56;
pub const END: u32 = 0xff57;
pub const INSERT: u32 = 0xff63;
pub const SHIFT: u32 = 0xffe1;
pub const CONTROL: u32 = 0xffe3;
pub const ALT: u32 = 0xffe9;
pub const ALT_GR: u32 = 0xfe03;
pub const SUPER: u32 = 0xffeb;
pub const DELETE: u32 = 0xffff;

pub const BUTTON_LEFT: u8 = 1;
pub const BUTTON_MIDDLE: u8 = 2;
pub const BUTTON_RIGHT: u8 = 4;
/// One notch of the wheel is a press and a release of one of these.
pub const WHEEL_UP: u8 = 8;
pub const WHEEL_DOWN: u8 = 16;
pub const WHEEL_LEFT: u8 = 32;
pub const WHEEL_RIGHT: u8 = 64;

/// F1 to F35.
pub fn function(number: u8) -> Option<u32> {
    (1..=35)
        .contains(&number)
        .then(|| 0xffbd + u32::from(number))
}

/// The keysym of a typed character. `None` for control characters that stand
/// for no key.
pub fn from_char(c: char) -> Option<u32> {
    Some(match c {
        '\u{8}' => BACKSPACE,
        '\t' => TAB,
        '\n' | '\r' => RETURN,
        '\u{1b}' => ESCAPE,
        '\u{7f}' => DELETE,
        _ if c.is_control() => return None,
        // Latin-1 keysyms are the characters themselves.
        ' '..='\u{ff}' => u32::from(c),
        _ => 0x0100_0000 | u32::from(c),
    })
}
