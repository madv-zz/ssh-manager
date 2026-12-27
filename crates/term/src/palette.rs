//! Terminal colours (the dark theme).

use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, NamedColor};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rgb(pub u8, pub u8, pub u8);

pub const FOREGROUND: Rgb = Rgb(0xd0, 0xd0, 0xd0);
pub const BACKGROUND: Rgb = Rgb(0x14, 0x14, 0x14);

/// The sixteen basic colours, normal then bright.
const BASIC: [Rgb; 16] = [
    Rgb(0x00, 0x00, 0x00),
    Rgb(0xcd, 0x31, 0x31),
    Rgb(0x0d, 0xbc, 0x79),
    Rgb(0xe5, 0xe5, 0x10),
    Rgb(0x3b, 0x8e, 0xea),
    Rgb(0xbc, 0x3f, 0xbc),
    Rgb(0x11, 0xa8, 0xcd),
    Rgb(0xe5, 0xe5, 0xe5),
    Rgb(0x66, 0x66, 0x66),
    Rgb(0xf1, 0x4c, 0x4c),
    Rgb(0x23, 0xd1, 0x8b),
    Rgb(0xf5, 0xf5, 0x43),
    Rgb(0x6c, 0xb6, 0xff),
    Rgb(0xd6, 0x70, 0xd6),
    Rgb(0x29, 0xb8, 0xdb),
    Rgb(0xff, 0xff, 0xff),
];

/// The colour of an entry in the 256-colour table.
fn indexed(index: u8) -> Rgb {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match index {
        0..16 => BASIC[usize::from(index)],
        16..232 => {
            let cube = usize::from(index - 16);
            Rgb(STEPS[cube / 36], STEPS[cube / 6 % 6], STEPS[cube % 6])
        }
        _ => {
            let grey = 8 + 10 * (index - 232);
            Rgb(grey, grey, grey)
        }
    }
}

fn color(color: Color) -> Rgb {
    match color {
        Color::Spec(rgb) => Rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(index) => indexed(index),
        Color::Named(NamedColor::Background) => BACKGROUND,
        Color::Named(name) => match u8::try_from(name as usize) {
            Ok(index) if index < 16 => BASIC[usize::from(index)],
            _ => FOREGROUND,
        },
    }
}

/// Foreground and background of a cell, with bold, dim and reverse applied.
pub fn resolve(foreground: Color, background: Color, flags: Flags) -> (Rgb, Rgb) {
    let mut front = match foreground {
        // Bold brightens the eight basic colours, as most terminals do.
        Color::Named(name) if flags.contains(Flags::BOLD) && (name as usize) < 8 => {
            BASIC[name as usize + 8]
        }
        other => color(other),
    };
    let mut back = color(background);
    if flags.contains(Flags::DIM) {
        front = Rgb(front.0 / 3 * 2, front.1 / 3 * 2, front.2 / 3 * 2);
    }
    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut front, &mut back);
    }
    (front, back)
}
