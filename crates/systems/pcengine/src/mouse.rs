//! PC Engine Mouse
//!
//! In the place of the directions of a pad it gives its movement in four parts of 4 bits: X
//! and Y, upper bits first. CLR goes on to the next part. When that has not happened for a
//! while, the mouse begins again. Movement to the left and up is positive.
//!
//! The left button is II and the right one is I. Run and Select are there too.

use crate::pad::buttons;
use emu_core::huc6260::MASTER_HZ;
use emu_core::options::OptionValue;
use serde::{Deserialize, Serialize};

/// Master clocks after which the mouse begins again: 550 µs
const TIMEOUT: u64 = (MASTER_HZ * 550e-6) as u64;

/// Where the mouse is
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MousePort {
    #[default]
    None,
    First,
    /// Needs the multitap
    Second,
}

impl MousePort {
    /// Number of the pad that it takes the place of
    pub fn index(self) -> Option<usize> {
        match self {
            Self::None => None,
            Self::First => Some(0),
            Self::Second => Some(1),
        }
    }
}

impl OptionValue for MousePort {
    fn choices() -> Vec<Self> {
        vec![Self::None, Self::First, Self::Second]
    }

    fn label(self) -> String {
        match self {
            Self::None => "Not connected",
            Self::First => "In place of pad 1",
            Self::Second => "In place of pad 2",
        }
        .into()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Mouse {
    #[serde(skip)]
    pub port: MousePort,
    /// Its own two buttons, like those of a pad
    #[serde(skip)]
    buttons: u16,
    /// Movement that the program does not know of yet
    #[serde(skip)]
    waiting: [i32; 2],
    /// Movement that the program reads, with the current part in the upper four bits
    parts: u16,
    /// Clock at which CLR last rose
    cleared_at: u64,
}

impl Mouse {
    /// Put the lines back, but keep what the user does.
    pub fn restore(&mut self, state: Self) {
        *self = Self {
            port: self.port,
            buttons: self.buttons,
            waiting: self.waiting,
            ..state
        };
    }

    /// The mouse has moved, to the right and down.
    pub fn move_by(&mut self, x: i32, y: i32) {
        for (sum, movement) in self.waiting.iter_mut().zip([x, y]) {
            *sum = sum.saturating_sub(movement).clamp(-1000, 1000);
        }
    }

    pub fn set_buttons(&mut self, left: bool, right: bool) {
        self.buttons = (left as u16 * buttons::II) | (right as u16 * buttons::I);
    }

    /// CLR has risen.
    pub fn clear(&mut self, clock: u64) {
        if clock.saturating_sub(self.cleared_at) > TIMEOUT {
            let [x, y] = self.waiting.map(|sum| sum.clamp(-127, 127));
            self.waiting[0] -= x;
            self.waiting[1] -= y;
            self.parts = u16::from_be_bytes([x as u8, y as u8]);
        } else {
            self.parts <<= 4;
        }
        self.cleared_at = clock;
    }

    /// The lower four bits of the port while SEL is high
    pub fn movement(&self) -> u8 {
        (self.parts >> 12) as u8
    }

    /// Its buttons, like those of a pad
    pub fn buttons(&self) -> u16 {
        self.buttons
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All parts, as a program asks for them once in a picture
    fn read(mouse: &mut Mouse, clock: &mut u64) -> [i8; 2] {
        *clock += 357_000;
        [0, 0].map(|_| {
            let [high, low] = [0, 0].map(|_| {
                *clock += 1000;
                mouse.clear(*clock);
                mouse.movement()
            });
            (high << 4 | low) as i8
        })
    }

    #[test]
    fn movement() {
        let (mut mouse, mut clock) = (Mouse::default(), 0);
        mouse.move_by(5, -200);
        // Left and up are positive, and what does not fit comes the next time.
        assert_eq!(read(&mut mouse, &mut clock), [-5, 127]);
        assert_eq!(read(&mut mouse, &mut clock), [0, 73]);
        mouse.move_by(-3, 1);
        assert_eq!(read(&mut mouse, &mut clock), [3, -1]);
        assert_eq!(read(&mut mouse, &mut clock), [0, 0]);
        // After the four parts there is nothing until it begins again.
        mouse.move_by(-3, 1);
        mouse.clear(clock + 1000);
        assert_eq!(mouse.movement(), 0);
        assert_eq!(read(&mut mouse, &mut clock), [3, -1]);
    }
}
