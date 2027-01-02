//! What the player does, as the client sends it

use serde::Deserialize;
use std::collections::BTreeMap;

/// Something that the player did
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Input {
    /// `code` is a virtual key of Windows, as `keyCode` in a browser
    Key {
        code: u8,
        down: bool,
    },
    /// To the right and down are positive
    MouseMove {
        x: i16,
        y: i16,
    },
    /// 1 to 3: left, middle and right
    MouseButton {
        button: u8,
        down: bool,
    },
    /// Steps, up is positive
    Wheel {
        steps: i8,
    },
    /// The light gun or the pen, for an app with [`crate::Controls::aim`]. `at` is the
    /// place in the picture, from 0 to 1 from the left and the top, or `None` beside it.
    Aim {
        at: Option<[f32; 2]>,
        down: bool,
    },
    Pad(Pad),
    /// All that is held on the touch screen, by the `id` of [`crate::Button`], from 0 to 1.
    /// What is not there is released.
    Hold {
        values: BTreeMap<String, f32>,
    },
}

/// All of a gamepad
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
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
