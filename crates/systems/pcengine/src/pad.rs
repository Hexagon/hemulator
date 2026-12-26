//! Control pads, and the multitap for five of them

use emu_core::options::OptionValue;
use serde::{Deserialize, Serialize};

/// Buttons of a pad, for [`crate::PcEngineSystem::set_buttons`]. The two buttons of
/// the first pads are I and II.
pub mod buttons {
    pub const UP: u16 = 0x001;
    pub const RIGHT: u16 = 0x002;
    pub const DOWN: u16 = 0x004;
    pub const LEFT: u16 = 0x008;
    pub const I: u16 = 0x010;
    pub const II: u16 = 0x020;
    pub const SELECT: u16 = 0x040;
    pub const RUN: u16 = 0x080;
    pub const III: u16 = 0x100;
    pub const IV: u16 = 0x200;
    pub const V: u16 = 0x400;
    pub const VI: u16 = 0x800;
}

/// Pads on a multitap
pub const PADS: usize = 5;

/// The kind of all pads
// TODO: Mouse, Avenue Pad 3 (three buttons) and Memory Base 128
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PadKind {
    #[default]
    TwoButtons,
    /// Avenue Pad 6. Only a few games know it, and others see buttons that are not
    /// pressed.
    SixButtons,
}

impl OptionValue for PadKind {
    fn choices() -> Vec<Self> {
        vec![Self::TwoButtons, Self::SixButtons]
    }

    fn label(self) -> String {
        match self {
            Self::TwoButtons => "2 buttons",
            Self::SixButtons => "6 buttons",
        }
        .into()
    }
}

/// Lines that the console drives
const SELECT: u8 = 1;
const CLEAR: u8 = 2;

/// The pad port with all that is connected to it
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Port {
    pub kind: PadKind,
    pub has_multitap: bool,
    pub buttons: [u16; PADS],
    lines: u8,
    /// Pad that the multitap has chosen
    pad: u8,
    /// A pad with six buttons shows the four new ones every second time.
    shows_more: bool,
}

impl Default for Port {
    fn default() -> Self {
        Self {
            kind: PadKind::default(),
            has_multitap: true,
            buttons: [0; PADS],
            lines: 0,
            pad: 0,
            shows_more: false,
        }
    }
}

impl Port {
    /// Put the lines back, but keep what is connected.
    pub fn reset(&mut self) {
        *self = Self {
            kind: self.kind,
            has_multitap: self.has_multitap,
            buttons: self.buttons,
            ..Self::default()
        };
    }

    /// Set the lines to the pads.
    pub fn write(&mut self, val: u8) {
        let rising = val & !self.lines;
        self.lines = val & (SELECT | CLEAR);
        if rising & CLEAR != 0 {
            self.shows_more = !self.shows_more;
        }
        if val & CLEAR != 0 {
            self.pad = 0;
        } else if rising & SELECT != 0 && self.pad < PADS as u8 {
            self.pad += 1;
        }
    }

    /// The lower four bits: 0 for a button that is pressed
    pub fn read(&self) -> u8 {
        let pad = if self.has_multitap { self.pad } else { 0 };
        let Some(pressed) = self.buttons.get(pad as usize) else {
            return 0;
        };
        if self.lines & CLEAR != 0 {
            return 0;
        }
        let has_directions = self.lines & SELECT != 0;
        let pressed = match (
            self.kind == PadKind::SixButtons && self.shows_more,
            has_directions,
        ) {
            // All directions at once is what the pad is known by.
            (true, true) => 0xF,
            (true, false) => pressed >> 8,
            (false, true) => Self::possible_directions(*pressed),
            (false, false) => pressed >> 4,
        };
        !pressed as u8 & 0xF
    }

    /// The pad cannot be pressed in two opposite directions.
    fn possible_directions(pressed: u16) -> u16 {
        let mut pressed = pressed;
        for both in [buttons::UP | buttons::DOWN, buttons::LEFT | buttons::RIGHT] {
            if pressed & both == both {
                pressed &= !both;
            }
        }
        pressed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read all pads like games do: directions in the lower four bits.
    fn read_all(port: &mut Port, count: usize) -> Vec<u8> {
        port.write(SELECT);
        port.write(SELECT | CLEAR);
        let mut read = Vec::new();
        for _ in 0..count {
            port.write(SELECT);
            let directions = port.read();
            port.write(0);
            read.push(!(directions | port.read() << 4));
        }
        read
    }

    #[test]
    fn five_pads() {
        let mut port = Port {
            buttons: [1, 2, 0x10, 0x80, 0x24],
            ..Port::default()
        };
        for _ in 0..2 {
            // After the last pad all lines are low.
            assert_eq!(read_all(&mut port, 6), [1, 2, 0x10, 0x80, 0x24, 0xFF]);
        }
        port.has_multitap = false;
        assert_eq!(read_all(&mut port, 3), [1; 3]);
        port.write(CLEAR);
        assert_eq!(port.read(), 0);
    }

    #[test]
    fn six_buttons() {
        let mut port = Port {
            kind: PadKind::SixButtons,
            buttons: [buttons::I | buttons::VI, buttons::III, 0, 0, 0],
            ..Port::default()
        };
        assert_eq!(read_all(&mut port, 2), [0x8F, 0x1F]);
        assert_eq!(read_all(&mut port, 2), [0x10, 0]);
        assert_eq!(read_all(&mut port, 2), [0x8F, 0x1F]);
    }

    #[test]
    fn opposite_directions() {
        let mut port = Port::default();
        port.buttons[0] = buttons::UP | buttons::DOWN | buttons::LEFT;
        assert_eq!(read_all(&mut port, 1), [buttons::LEFT as u8]);
    }
}
