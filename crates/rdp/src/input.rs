//! Keyboard and mouse, as RDP input events.

use ironrdp::input::{MousePosition, Operation, Scancode, WheelRotations};

/// A key by its PC scan code (set 1), as Windows uses it: `0x1e` is the key
/// labelled A on a US keyboard; `extended` marks the `E0` keys such as the
/// arrows and the right Control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub code: u8,
    pub extended: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

/// What the user does. The `Debug` of the key variants says which key, so it
/// must not be logged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    KeyDown(Key),
    KeyUp(Key),
    /// A character typed directly, independent of the keyboard layout.
    CharDown(char),
    CharUp(char),
    /// Pixels from the top left corner of the remote screen.
    MouseMove {
        x: u16,
        y: u16,
    },
    MouseDown(MouseButton),
    MouseUp(MouseButton),
    /// 120 is one notch; positive is up or to the right.
    Wheel {
        vertical: bool,
        units: i16,
    },
}

/// The position is kept on a screen of `width` by `height`.
pub(crate) fn operation(input: Input, width: u16, height: u16) -> Operation {
    let scancode = |key: Key| Scancode::from_u8(key.extended, key.code);
    let button = |button| match button {
        MouseButton::Left => ironrdp::input::MouseButton::Left,
        MouseButton::Middle => ironrdp::input::MouseButton::Middle,
        MouseButton::Right => ironrdp::input::MouseButton::Right,
        MouseButton::Back => ironrdp::input::MouseButton::X1,
        MouseButton::Forward => ironrdp::input::MouseButton::X2,
    };
    match input {
        Input::KeyDown(key) => Operation::KeyPressed(scancode(key)),
        Input::KeyUp(key) => Operation::KeyReleased(scancode(key)),
        Input::CharDown(c) => Operation::UnicodeKeyPressed(c),
        Input::CharUp(c) => Operation::UnicodeKeyReleased(c),
        Input::MouseMove { x, y } => Operation::MouseMove(MousePosition {
            x: x.min(width.saturating_sub(1)),
            y: y.min(height.saturating_sub(1)),
        }),
        Input::MouseDown(b) => Operation::MouseButtonPressed(button(b)),
        Input::MouseUp(b) => Operation::MouseButtonReleased(button(b)),
        Input::Wheel { vertical, units } => Operation::WheelRotations(WheelRotations {
            is_vertical: vertical,
            rotation_units: units,
        }),
    }
}

#[cfg(test)]
mod tests {
    use ironrdp::input::Database;
    use ironrdp::pdu::input::fast_path::{FastPathInputEvent, KeyboardFlags};
    use ironrdp::pdu::input::mouse::PointerFlags;

    use super::*;

    fn events(inputs: &[Input]) -> Vec<FastPathInputEvent> {
        let mut state = Database::new();
        state
            .apply(inputs.iter().map(|&i| operation(i, 800, 600)))
            .into_vec()
    }

    #[test]
    fn keys_carry_scan_code_and_flags() {
        let right_control = Key {
            code: 0x1d,
            extended: true,
        };
        assert_eq!(
            events(&[Input::KeyDown(right_control), Input::KeyUp(right_control)]),
            [
                FastPathInputEvent::KeyboardEvent(KeyboardFlags::EXTENDED, 0x1d),
                FastPathInputEvent::KeyboardEvent(
                    KeyboardFlags::EXTENDED | KeyboardFlags::RELEASE,
                    0x1d
                ),
            ]
        );
    }

    #[test]
    fn a_character_outside_the_basic_plane_is_two_units() {
        assert_eq!(
            events(&[Input::CharDown('\u{1f600}')]),
            [
                FastPathInputEvent::UnicodeKeyboardEvent(KeyboardFlags::empty(), 0xd83d),
                FastPathInputEvent::UnicodeKeyboardEvent(KeyboardFlags::empty(), 0xde00),
            ]
        );
    }

    #[test]
    fn the_mouse_stays_on_the_screen_and_buttons_carry_the_position() {
        let events = events(&[
            Input::MouseMove { x: 5000, y: 9 },
            Input::MouseDown(MouseButton::Right),
        ]);
        let [
            FastPathInputEvent::MouseEvent(moved),
            FastPathInputEvent::MouseEvent(pressed),
        ] = events.as_slice()
        else {
            panic!("{events:?}");
        };
        assert_eq!((moved.x_position, moved.y_position), (799, 9));
        assert_eq!((pressed.x_position, pressed.y_position), (799, 9));
        assert_eq!(
            pressed.flags,
            PointerFlags::DOWN | PointerFlags::RIGHT_BUTTON
        );
    }

    #[test]
    fn release_all_lifts_what_is_held() {
        let mut state = Database::new();
        let a = Key {
            code: 0x1e,
            extended: false,
        };
        state.apply([operation(Input::KeyDown(a), 800, 600)]);
        assert_eq!(
            state.release_all().into_vec(),
            [FastPathInputEvent::KeyboardEvent(
                KeyboardFlags::RELEASE,
                0x1e
            )]
        );
    }
}
