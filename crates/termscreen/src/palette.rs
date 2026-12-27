//! Terminal colours.

use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, NamedColor};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// The colours of a light or a dark screen.
#[derive(Debug, Eq, PartialEq)]
pub struct Theme {
    pub foreground: Rgb,
    pub background: Rgb,
    /// The sixteen basic colours, normal then bright.
    basic: [Rgb; 16],
}

impl Theme {
    /// One of the sixteen basic colours, by its number in a terminal.
    pub fn basic(&self, number: usize) -> Rgb {
        self.basic[number % 16]
    }
}

pub const DARK: Theme = Theme {
    foreground: Rgb(0xd0, 0xd0, 0xd0),
    background: Rgb(0x14, 0x14, 0x14),
    basic: [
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
    ],
};

/// Darker shades, so that coloured text stays readable on white.
pub const LIGHT: Theme = Theme {
    foreground: Rgb(0x1a, 0x1a, 0x1a),
    background: Rgb(0xfa, 0xfa, 0xfa),
    basic: [
        Rgb(0x00, 0x00, 0x00),
        Rgb(0xb0, 0x1f, 0x1f),
        Rgb(0x0f, 0x6e, 0x0f),
        Rgb(0x80, 0x6c, 0x00),
        Rgb(0x04, 0x51, 0xa5),
        Rgb(0x9a, 0x0a, 0x9a),
        Rgb(0x04, 0x6c, 0x88),
        Rgb(0x55, 0x55, 0x55),
        Rgb(0x66, 0x66, 0x66),
        Rgb(0xcd, 0x31, 0x31),
        Rgb(0x14, 0x86, 0x14),
        Rgb(0x94, 0x7e, 0x00),
        Rgb(0x1a, 0x6f, 0xd0),
        Rgb(0xbc, 0x05, 0xbc),
        Rgb(0x05, 0x85, 0xa8),
        Rgb(0x8a, 0x8a, 0x8a),
    ],
};

/// The colour of an entry in the 256-colour table.
fn indexed(index: u8, theme: &Theme) -> Rgb {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match index {
        0..16 => theme.basic[usize::from(index)],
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

fn color(color: Color, theme: &Theme) -> Rgb {
    match color {
        Color::Spec(rgb) => Rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(index) => indexed(index, theme),
        Color::Named(NamedColor::Background) => theme.background,
        Color::Named(name) => match u8::try_from(name as usize) {
            Ok(index) if index < 16 => theme.basic[usize::from(index)],
            _ => theme.foreground,
        },
    }
}

/// Foreground and background of a cell, with bold, dim and reverse applied.
pub fn resolve(foreground: Color, background: Color, flags: Flags, theme: &Theme) -> (Rgb, Rgb) {
    let mut front = match foreground {
        // Bold brightens the eight basic colours, as most terminals do.
        Color::Named(name) if flags.contains(Flags::BOLD) && (name as usize) < 8 => {
            theme.basic[name as usize + 8]
        }
        other => color(other, theme),
    };
    let mut back = color(background, theme);
    if flags.contains(Flags::DIM) {
        front = Rgb(front.0 / 3 * 2, front.1 / 3 * 2, front.2 / 3 * 2);
    }
    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut front, &mut back);
    }
    (front, back)
}
