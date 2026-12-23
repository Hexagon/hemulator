//! Joysticks and console switches.

use serde::{Deserialize, Serialize};

// TODO: light gun, paddles, trackball, keypad, driving controller (see TODO.md)

/// The 7800's joystick with two buttons (Pro-Line, or the European pad). Games
/// for one button get both on the same line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Controller {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    /// Left and right button. The left one is the main fire button.
    pub buttons: [bool; 2],
}

impl Controller {
    /// Levels of the direction lines (0 = pressed): up, down, left, right from
    /// bit 0
    pub fn directions(&self) -> u8 {
        0x0F & !(self.up as u8
            | (self.down as u8) << 1
            | (self.left as u8) << 2
            | (self.right as u8) << 3)
    }
}

/// Switches on the console
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switches {
    pub reset: bool,
    pub select: bool,
    pub pause: bool,
    /// Left and right difficulty switch: `true` in the right position (A)
    pub difficulty: [bool; 2],
}

impl Switches {
    /// Levels of the RIOT's port B. The unused lines are pulled up.
    pub fn lines(&self) -> u8 {
        !(self.reset as u8
            | (self.select as u8) << 1
            | (self.pause as u8) << 3
            | (!self.difficulty[0] as u8) << 6
            | (!self.difficulty[1] as u8) << 7)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines() {
        let c = Controller {
            up: true,
            right: true,
            ..Default::default()
        };
        assert_eq!(c.directions(), 0b0110);
        let mut s = Switches::default();
        assert_eq!(s.lines(), 0x3F);
        s.pause = true;
        s.difficulty = [true, false];
        assert_eq!(s.lines(), 0x77);
    }
}
