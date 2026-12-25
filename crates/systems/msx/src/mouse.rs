//! MSX mouse
//!
//! It is connected to a joystick port and gives its movement in four parts of 4
//! bits, in the place of the directions: X and Y, upper bits first. The program
//! asks for the next part by changing pin 8. The BIOS goes on for a second round,
//! in which a mouse says that it has not moved. When nothing has been asked for a
//! while, the mouse begins again.
//!
//! Movement to the left and up is positive.
//!
//! # References
//! - <https://www.msx.org/wiki/Mouse/Trackball>
//! - <http://map.grauw.nl/resources/msx_io_ports.php#psg>

use crate::bus::{buttons, CPU_HZ};
use serde::{Deserialize, Serialize};

/// Time after which the mouse begins again
const TIMEOUT: u64 = (CPU_HZ * 0.0015) as u64;

/// Parts of two rounds
const PARTS: u8 = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mouse {
    /// Movement that the program does not know of yet
    waiting: [i32; 2],
    /// Movement of the current round
    reported: [i8; 2],
    /// Pressed buttons as lines of the port
    buttons: u8,
    part: u8,
    strobe: bool,
    /// Cycle of the last change of pin 8
    changed_at: u64,
}

impl Default for Mouse {
    fn default() -> Self {
        Self {
            waiting: [0; 2],
            reported: [0; 2],
            buttons: 0,
            part: PARTS - 1,
            strobe: false,
            changed_at: 0,
        }
    }
}

impl Mouse {
    /// The mouse has moved, to the right and down.
    pub fn move_by(&mut self, x: i32, y: i32) {
        for (sum, movement) in self.waiting.iter_mut().zip([x, y]) {
            *sum = (*sum - movement).clamp(-1000, 1000);
        }
    }

    pub fn set_buttons(&mut self, left: bool, right: bool) {
        self.buttons = (left as u8 * buttons::TRIGGER_A) | (right as u8 * buttons::TRIGGER_B);
    }

    /// Set pin 8, at a CPU cycle.
    pub fn set_strobe(&mut self, level: bool, now: u64) {
        if level == self.strobe {
            return;
        }
        self.strobe = level;
        if now.saturating_sub(self.changed_at) > TIMEOUT {
            self.part = PARTS - 1;
        }
        self.changed_at = now;
        // The upper bits come while the pin is high.
        if level != (self.part % 2 == 1) {
            return;
        }
        self.part = (self.part + 1) % PARTS;
        match self.part {
            0 => {
                self.reported = self.waiting.map(|sum| sum.clamp(-127, 127) as i8);
                for (sum, reported) in self.waiting.iter_mut().zip(self.reported) {
                    *sum -= reported as i32;
                }
            }
            4 => self.reported = [0; 2],
            _ => {}
        }
    }

    /// Lines of the port, active low
    pub fn lines(&self) -> u8 {
        let value = self.reported[self.part as usize / 2 % 2] as u8;
        let part = if self.part.is_multiple_of(2) {
            value >> 4
        } else {
            value & 0x0F
        };
        part | !self.buttons & (buttons::TRIGGER_A | buttons::TRIGGER_B)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read the four parts of a round
    fn round(mouse: &mut Mouse, now: &mut u64) -> [i8; 2] {
        [0, 1].map(|_| {
            let [high, low] = [true, false].map(|level| {
                *now += 100;
                mouse.set_strobe(level, *now);
                mouse.lines() & 0x0F
            });
            (high << 4 | low) as i8
        })
    }

    #[test]
    fn reports_its_movement_once() {
        let (mut mouse, mut now) = (Mouse::default(), 0);
        mouse.move_by(5, -200);
        assert_eq!(round(&mut mouse, &mut now), [-5, 127]);
        assert_eq!(round(&mut mouse, &mut now), [0, 0]);
        // What did not fit comes in the next round
        assert_eq!(round(&mut mouse, &mut now), [0, 73]);
    }

    #[test]
    fn begins_again_after_a_while() {
        let (mut mouse, mut now) = (Mouse::default(), 0);
        for _ in 0..3 {
            mouse.move_by(-3, 1);
            assert_eq!(round(&mut mouse, &mut now), [3, -1]);
            now += TIMEOUT;
        }
    }

    #[test]
    fn buttons_are_the_triggers() {
        let mut mouse = Mouse::default();
        assert_eq!(mouse.lines(), 0x30);
        mouse.set_buttons(true, false);
        assert_eq!(mouse.lines(), 0x20);
        mouse.set_buttons(false, true);
        assert_eq!(mouse.lines(), 0x10);
    }
}
