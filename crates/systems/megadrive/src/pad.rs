//! Control pads and the ports they are connected to

use serde::{Deserialize, Serialize};

/// Buttons of a pad, for [`crate::MegaDriveSystem::set_buttons`]
pub mod buttons {
    pub const UP: u16 = 0x001;
    pub const DOWN: u16 = 0x002;
    pub const LEFT: u16 = 0x004;
    pub const RIGHT: u16 = 0x008;
    pub const B: u16 = 0x010;
    pub const C: u16 = 0x020;
    pub const A: u16 = 0x040;
    pub const START: u16 = 0x080;
    pub const Z: u16 = 0x100;
    pub const Y: u16 = 0x200;
    pub const X: u16 = 0x400;
    pub const MODE: u16 = 0x800;
}

/// What is connected to a port
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PadKind {
    None,
    ThreeButtons,
    #[default]
    SixButtons,
}

impl emu_core::options::OptionValue for PadKind {
    fn choices() -> Vec<Self> {
        vec![Self::SixButtons, Self::ThreeButtons, Self::None]
    }

    fn label(self) -> String {
        match self {
            Self::None => "None",
            Self::ThreeButtons => "3 buttons",
            Self::SixButtons => "6 buttons",
        }
        .into()
    }
}

/// Select line of the port
const TH: u8 = 0x40;
/// Master clocks after which a pad with six buttons begins from the start: 1.5 ms
const TIMEOUT: u64 = 80_000;

/// One of the ports, with the pad on it
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Port {
    pub kind: PadKind,
    pub buttons: u16,
    data: u8,
    /// Lines that the console drives
    outputs: u8,
    serial: [u8; 3],
    /// How often the select line has fallen, and when it last did
    falls: u8,
    fall_clock: u64,
}

impl Port {
    pub fn new(kind: PadKind) -> Self {
        Self {
            kind,
            ..Self::default()
        }
    }

    /// Put the registers back, but keep the pad.
    pub fn reset(&mut self) {
        *self = Self {
            buttons: self.buttons,
            ..Self::new(self.kind)
        };
    }

    /// The select line has a resistor that pulls it up.
    fn select(&self) -> bool {
        (self.data | !self.outputs) & TH != 0
    }

    fn change(&mut self, now: u64, change: impl Fn(&mut Self)) {
        let was_high = self.select();
        change(self);
        if was_high && !self.select() {
            if now > self.fall_clock + TIMEOUT {
                self.falls = 0;
            }
            self.falls = self.falls.saturating_add(1);
            self.fall_clock = now;
        }
    }

    pub fn write_data(&mut self, val: u8, now: u64) {
        self.change(now, |port| port.data = val);
    }

    pub fn write_control(&mut self, val: u8, now: u64) {
        self.change(now, |port| port.outputs = val);
    }

    pub fn read_control(&self) -> u8 {
        self.outputs
    }

    pub fn read_data(&self, now: u64) -> u8 {
        let outputs = self.outputs | 0x80;
        self.data & outputs | self.lines(now) & !outputs
    }

    /// Lines that the pad drives. A pressed button is 0.
    fn lines(&self, now: u64) -> u8 {
        let part = |shift: u16| !(self.buttons >> shift) as u8;
        let falls = match self.kind {
            PadKind::None => return 0x7F,
            PadKind::ThreeButtons => 0,
            PadKind::SixButtons if now > self.fall_clock + TIMEOUT => 0,
            PadKind::SixButtons => self.falls,
        };
        if self.select() {
            let directions = if falls == 3 { part(8) } else { part(0) };
            TH | part(0) & 0x30 | directions & 0x0F
        } else {
            let directions = match falls {
                3 => 0x00,
                4 => 0x0F,
                // Left and right at once tell a pad from other devices.
                _ => part(0) & 0x03,
            };
            part(2) & 0x30 | directions
        }
    }

    pub fn read_serial(&self, register: usize) -> u8 {
        self.serial[register]
    }

    pub fn write_serial(&mut self, register: usize, val: u8) {
        self.serial[register] = val;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all(port: &mut Port, start: u64) -> Vec<u8> {
        let mut result = Vec::new();
        for n in 0..5 {
            for val in [0x40, 0x00] {
                let now = start + n * 200;
                port.write_data(val, now);
                result.push(port.read_data(now));
            }
        }
        result
    }

    #[test]
    fn three_buttons() {
        let mut port = Port::new(PadKind::ThreeButtons);
        port.write_control(0x40, 0);
        assert_eq!(read_all(&mut port, 100_000)[..4], [0x7F, 0x33, 0x7F, 0x33]);
        port.buttons = buttons::A | buttons::C | buttons::UP | buttons::LEFT;
        assert_eq!(read_all(&mut port, 200_000)[..2], [0x5A, 0x22]);
    }

    #[test]
    fn six_buttons_after_the_third_fall() {
        let mut port = Port::new(PadKind::SixButtons);
        port.write_control(0x40, 0);
        port.buttons = buttons::X | buttons::START;
        let expected = [0x7F, 0x13, 0x7F, 0x13, 0x7F, 0x10, 0x7B, 0x1F, 0x7F, 0x13];
        assert_eq!(read_all(&mut port, 100_000), expected);
        // It begins again after a while.
        assert_eq!(read_all(&mut port, 300_000), expected);
    }

    #[test]
    fn nothing_connected() {
        let mut port = Port::new(PadKind::None);
        port.write_control(0x40, 0);
        port.write_data(0x00, 0);
        assert_eq!(port.read_data(0), 0x3F);
    }
}
