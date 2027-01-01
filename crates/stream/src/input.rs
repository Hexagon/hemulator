//! What the player does, as the client sends it

/// Something that the player did
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// `code` is a virtual key of Windows
    Key {
        code: u8,
        down: bool,
    },
    Text(String),
    MouseMove {
        x: i16,
        y: i16,
    },
    /// To a place in a picture with this size
    MouseTo {
        x: i16,
        y: i16,
        width: i16,
        height: i16,
    },
    /// 1 to 5: left, middle, right, back and forward
    MouseButton {
        button: u8,
        down: bool,
    },
    /// 120 for each step, and up or right is positive
    Wheel {
        x: i16,
        y: i16,
    },
    Pad(Pad),
}

/// All of a gamepad
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pad {
    pub index: u16,
    /// A bit for each gamepad that the client has
    pub connected: u16,
    /// See [`buttons`]
    pub buttons: u32,
    /// Left and right, from 0 to 255
    pub triggers: [u8; 2],
    /// Left and right, x and y. Right and up are positive.
    pub sticks: [[i16; 2]; 2],
}

/// The bits of [`Pad::buttons`]
pub mod buttons {
    pub const UP: u32 = 0x0001;
    pub const DOWN: u32 = 0x0002;
    pub const LEFT: u32 = 0x0004;
    pub const RIGHT: u32 = 0x0008;
    pub const START: u32 = 0x0010;
    pub const BACK: u32 = 0x0020;
    pub const LEFT_STICK: u32 = 0x0040;
    pub const RIGHT_STICK: u32 = 0x0080;
    pub const LEFT_SHOULDER: u32 = 0x0100;
    pub const RIGHT_SHOULDER: u32 = 0x0200;
    pub const GUIDE: u32 = 0x0400;
    pub const A: u32 = 0x1000;
    pub const B: u32 = 0x2000;
    pub const X: u32 = 0x4000;
    pub const Y: u32 = 0x8000;
}

const KEY_DOWN: u32 = 0x03;
const KEY_UP: u32 = 0x04;
const MOUSE_TO: u32 = 0x05;
const MOUSE_MOVE: u32 = 0x07;
const BUTTON_DOWN: u32 = 0x08;
const BUTTON_UP: u32 = 0x09;
const WHEEL: u32 = 0x0a;
const PAD: u32 = 0x0c;
const TEXT: u32 = 0x17;
const WHEEL_SIDEWAYS: u32 = 0x5500_0001;

impl Input {
    /// `None` for what is broken, and for what we do not use, such as touch
    pub fn parse(data: &[u8]) -> Option<Self> {
        let (&kind, data) = data.split_first_chunk::<4>()?;
        let bytes = |at: usize| Some([*data.get(at)?, *data.get(at + 1)?]);
        // The mouse comes as big-endian and all else as little-endian
        let big = |at| bytes(at).map(i16::from_be_bytes);
        let small = |at| bytes(at).map(u16::from_le_bytes);
        let signed = |at| bytes(at).map(i16::from_le_bytes);
        let kind = u32::from_le_bytes(kind);
        Some(match kind {
            KEY_DOWN | KEY_UP => Self::Key {
                // The high byte only says that it is a virtual key
                code: small(1)? as u8,
                down: kind == KEY_DOWN,
            },
            TEXT => Self::Text(std::str::from_utf8(data).ok()?.to_string()),
            MOUSE_MOVE => Self::MouseMove {
                x: big(0)?,
                y: big(2)?,
            },
            MOUSE_TO => Self::MouseTo {
                x: big(0)?,
                y: big(2)?,
                width: big(6)?,
                height: big(8)?,
            },
            BUTTON_DOWN | BUTTON_UP => Self::MouseButton {
                button: *data.first()?,
                down: kind == BUTTON_DOWN,
            },
            WHEEL => Self::Wheel { x: 0, y: big(0)? },
            WHEEL_SIDEWAYS => Self::Wheel { x: big(0)?, y: 0 },
            PAD => Self::Pad(Pad {
                index: small(2)?,
                connected: small(4)?,
                buttons: u32::from(small(8)?) | u32::from(small(22).unwrap_or(0)) << 16,
                triggers: bytes(10)?,
                sticks: [[signed(12)?, signed(14)?], [signed(16)?, signed(18)?]],
            }),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_mouse() {
        let parse = |kind: u32, data: &[u8]| Input::parse(&[&kind.to_le_bytes(), data].concat());
        let key = Input::Key {
            code: 0x41,
            down: true,
        };
        assert_eq!(parse(3, &[0, 0x41, 0x80, 0, 0, 0]), Some(key));
        let moved = Input::MouseMove { x: -2, y: 300 };
        assert_eq!(parse(7, &[0xff, 0xfe, 1, 44]), Some(moved));
        let to = Input::MouseTo {
            x: 1,
            y: 2,
            width: 1280,
            height: 720,
        };
        assert_eq!(parse(5, &[0, 1, 0, 2, 0, 0, 5, 0, 2, 0xd0]), Some(to));
        assert_eq!(parse(0x17, "å".as_bytes()), Some(Input::Text("å".into())));
        assert_eq!(parse(0x5500_0002, &[0; 40]), None);
        assert_eq!(parse(7, &[0; 3]), None);
    }

    #[test]
    fn a_gamepad_has_all_its_values() {
        let data = [
            12, 0, 0, 0, 0x1a, 0, 1, 0, 3, 0, 0x14, 0, 0x01, 0x10, 255, 7, 0, 0x80, 0xff, 0x7f, 1,
            0, 0, 0, 0x9c, 0, 1, 0, 0x55, 0,
        ];
        let pad = Pad {
            index: 1,
            connected: 3,
            buttons: buttons::A | buttons::UP | 0x1_0000,
            triggers: [255, 7],
            sticks: [[-32768, 32767], [1, 0]],
        };
        assert_eq!(Input::parse(&data), Some(Input::Pad(pad)));
        // Before a client has more buttons, and when it is cut off
        let Some(Input::Pad(old)) = Input::parse(&data[..24]) else {
            panic!("the old form is as long as this");
        };
        assert_eq!(old.buttons, buttons::A | buttons::UP);
        assert_eq!(Input::parse(&data[..23]), None);
    }
}
