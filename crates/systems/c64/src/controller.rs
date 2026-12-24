//! What is plugged into the two control ports
//!
//! A control port has five switches, which CIA 1 sees together with the
//! keyboard, and two inputs for potentiometers. The SID measures these, but
//! only those of one port at a time: bits 6 and 7 of CIA 1's port A connect
//! port 1 and port 2.
//!
//! # References
//!
//! - Commodore 64 Programmer's Reference Guide, "Paddles"
//! - Commodore, "1351 Mouse User's Manual" (1986), "Proportional mode"

use emu_core::options::OptionValue;

/// Bits of the switches
pub const UP: u8 = 0x01;
pub const DOWN: u8 = 0x02;
pub const LEFT: u8 = 0x04;
pub const RIGHT: u8 = 0x08;
pub const FIRE: u8 = 0x10;

/// Reading of a potentiometer input with nothing connected to it
pub const OPEN: u8 = 0xFF;

/// The mouse moves by less than half the range of its position between two
/// looks of a program at it, or it would seem to go the other way.
const MAX_MOTION: f32 = 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ControllerKind {
    #[default]
    Joystick,
    /// A pair of paddles
    Paddles,
    /// Commodore 1351 in proportional mode
    Mouse,
}

impl OptionValue for ControllerKind {
    fn choices() -> Vec<Self> {
        vec![Self::Joystick, Self::Paddles, Self::Mouse]
    }

    fn label(self) -> String {
        match self {
            Self::Joystick => "Joystick",
            Self::Paddles => "Paddles",
            Self::Mouse => "Mouse (1351)",
        }
        .into()
    }
}

/// A control port with its controller
#[derive(Debug, Clone, Default)]
pub struct ControlPort {
    kind: ControllerKind,
    /// Closed switches. The buttons of the paddles are LEFT and RIGHT, those
    /// of the mouse FIRE (left) and UP (right).
    pub switches: u8,
    /// Resistance of the paddles, from 0.0 (turned right) to 1.0
    paddles: [f32; 2],
    /// Position of the mouse, to the right and up, modulo 128
    mouse: [f32; 2],
}

impl ControlPort {
    pub fn kind(&self) -> ControllerKind {
        self.kind
    }

    /// Plug in another controller.
    pub fn set_kind(&mut self, kind: ControllerKind) {
        if kind != self.kind {
            *self = Self {
                kind,
                paddles: [0.5; 2],
                ..Self::default()
            };
        }
    }

    /// Turn one of the paddles to the right by a part of its whole range.
    pub fn turn_paddle(&mut self, paddle: usize, turn: f32) {
        let paddle = &mut self.paddles[paddle & 1];
        *paddle = (*paddle - turn).clamp(0.0, 1.0);
    }

    /// Move the mouse to the right and down, in its own steps.
    pub fn move_mouse(&mut self, right: f32, down: f32) {
        for (position, motion) in self.mouse.iter_mut().zip([right, -down]) {
            let motion = motion.clamp(-MAX_MOTION, MAX_MOTION);
            *position = (*position + motion).rem_euclid(128.0);
        }
    }

    /// Readings of the X and Y inputs
    pub fn pots(&self) -> [u8; 2] {
        match self.kind {
            ControllerKind::Joystick => [OPEN; 2],
            ControllerKind::Paddles => self.paddles.map(|p| (p * 255.0) as u8),
            // The mouse answers in the middle of the SID's range, with the
            // position in bits 1 to 6 and a bit of noise below it.
            ControllerKind::Mouse => self.mouse.map(|p| 0x40 + (p as u8 & 0x7F)),
        }
    }
}

/// Reading with the inputs of both ports connected to each other
pub fn parallel(a: u8, b: u8) -> u8 {
    match (a, b) {
        (OPEN, other) | (other, OPEN) => other,
        (0, _) | (_, 0) => 0,
        (a, b) => (a as u16 * b as u16 / (a as u16 + b as u16)) as u8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paddles_stop_at_the_ends() {
        let mut port = ControlPort::default();
        assert_eq!(port.pots(), [OPEN; 2]);
        port.set_kind(ControllerKind::Paddles);
        assert_eq!(port.pots(), [127, 127]);
        port.turn_paddle(0, 2.0);
        port.turn_paddle(1, -2.0);
        assert_eq!(port.pots(), [0, 255]);
    }

    #[test]
    fn mouse_wraps_around() {
        let mut port = ControlPort::default();
        port.set_kind(ControllerKind::Mouse);
        port.move_mouse(-3.0, -5.0);
        assert_eq!(port.pots(), [0x40 + 125, 0x45]);
        port.move_mouse(4.0, 6.0);
        assert_eq!(port.pots(), [0x41, 0x40 + 127]);
        // Faster than programs can follow
        port.move_mouse(1000.0, 0.0);
        assert_eq!(port.pots()[0], 0x41 + 60);
    }

    #[test]
    fn both_ports_at_once() {
        assert_eq!(parallel(OPEN, OPEN), OPEN);
        assert_eq!(parallel(100, OPEN), 100);
        assert_eq!(parallel(100, 100), 50);
        assert_eq!(parallel(0, 0), 0);
    }
}
