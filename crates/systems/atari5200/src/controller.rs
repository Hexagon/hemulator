//! Atari 5200 controllers: the CX52 with an analog stick, a keypad and two fire
//! buttons, and the CX53 with a trackball in place of the stick.

use emu_core::options::OptionValue;

/// Pot count of a stick without power (CONSOL bit 2 off)
pub(crate) const UNPOWERED: u8 = 228;
/// Pot count with the stick centered
const CENTER: f32 = 114.0;
/// Counts from the center to the end of the travel
const TRAVEL: f32 = 106.0;
/// How far the counts move for each step of the trackball in a frame. An estimate.
const COUNTS_PER_STEP: f32 = 3.0;

/// What is plugged into the first port
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ControllerKind {
    #[default]
    Joystick,
    Trackball,
}

impl OptionValue for ControllerKind {
    fn choices() -> Vec<Self> {
        vec![Self::Joystick, Self::Trackball]
    }

    fn label(self) -> String {
        self.value()
    }
}

/// Keypad and console keys. The value is what POKEY's key scan finds in bits
/// 1-4 of KBCODE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Key {
    Pound = 1,
    Num0 = 2,
    Star = 3,
    Reset = 4,
    Num9 = 5,
    Num8 = 6,
    Num7 = 7,
    Pause = 8,
    Num6 = 9,
    Num5 = 10,
    Num4 = 11,
    Start = 12,
    Num3 = 13,
    Num2 = 14,
    Num1 = 15,
}

/// The keypad in the order 0-9, *, #
pub const KEYPAD: [Key; 12] = [
    Key::Num0,
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
    Key::Star,
    Key::Pound,
];

/// State of one controller
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Controller {
    /// Stick position as pot counts: left and up are low
    pub x: u8,
    pub y: u8,
    /// Bottom fire button
    pub fire: bool,
    /// Top fire button
    pub top_fire: bool,
    /// Trackballs have their own power, so games find them by the counts when the
    /// console turns the sticks off.
    pub(crate) kind: ControllerKind,
    keys: u16,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            x: CENTER as u8,
            y: CENTER as u8,
            fire: false,
            top_fire: false,
            kind: ControllerKind::default(),
            keys: 0,
        }
    }
}

impl Controller {
    /// Set the stick, from -1.0 (left, up) to 1.0 (right, down).
    pub fn set_stick(&mut self, x: f32, y: f32) {
        let count = |v: f32| (CENTER + v.clamp(-1.0, 1.0) * TRAVEL).round() as u8;
        self.x = count(x);
        self.y = count(y);
    }

    /// Roll the trackball by a number of steps in a frame. It shows the speed as a
    /// stick shows its position.
    pub fn roll(&mut self, right: f32, down: f32) {
        let axis = |steps: f32| steps * COUNTS_PER_STEP / TRAVEL;
        self.set_stick(axis(right), axis(down));
    }

    /// Counts of both axes while the console powers the sticks, or does not
    pub(crate) fn counts(&self, powered: bool) -> (u8, u8) {
        match self.kind {
            _ if powered => (self.x, self.y),
            ControllerKind::Joystick => (UNPOWERED, UNPOWERED),
            ControllerKind::Trackball => (CENTER as u8, CENTER as u8),
        }
    }

    pub fn set_key(&mut self, key: Key, pressed: bool) {
        let bit = 1 << key as u8;
        if pressed {
            self.keys |= bit;
        } else {
            self.keys &= !bit;
        }
    }

    /// The keys as POKEY's 64-key matrix. Scan lines 0 and 5 are not
    /// connected, so each key appears four times.
    pub(crate) fn key_matrix(&self) -> u64 {
        (0..64)
            .filter(|code| self.keys >> (code >> 1 & 15) & 1 != 0)
            .fold(0, |matrix, code| matrix | 1 << code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_repeat_in_the_matrix() {
        let mut c = Controller::default();
        c.set_key(Key::Num0, true);
        assert_eq!(c.key_matrix(), 0x30_0000_0030);
        c.set_key(Key::Num0, false);
        assert_eq!(c.key_matrix(), 0);
    }

    #[test]
    fn stick_range() {
        let mut c = Controller::default();
        assert_eq!((c.x, c.y), (114, 114));
        c.set_stick(-1.0, 1.0);
        assert_eq!((c.x, c.y), (8, 220));
        c.set_stick(-9.0, 9.0);
        assert_eq!((c.x, c.y), (8, 220));
    }
}
