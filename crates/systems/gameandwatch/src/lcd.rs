//! Persistence of the LCD.
//!
//! Liquid crystals react slowly, and the shift register chips show garbage
//! for a moment while a new picture is shifted in. Every segment therefore
//! gets a counter that rises while it is driven and falls while it is not,
//! and it is visible once the counter passes a threshold.

use serde::{Deserialize, Serialize};

use crate::cpu::{SegmentBits, CLOCK_HZ, MAX_SEGMENTS};

/// How often the counters are updated.
const UPDATE_HZ: u32 = 1024;

/// Crystal clocks between two updates.
pub const CLOCKS_PER_UPDATE: u32 = CLOCK_HZ / UPDATE_HZ;

/// Response of the glass, in updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Response {
    /// Time from driven until visible.
    pub on: u8,
    /// Time from undriven until invisible, after a long time on.
    pub off: u8,
}

impl Default for Response {
    fn default() -> Self {
        Self { on: 8, off: 17 }
    }
}

/// Visible state of every LCD segment.
#[derive(Clone, Serialize, Deserialize)]
pub struct Lcd {
    level: Vec<u8>,
}

impl Default for Lcd {
    fn default() -> Self {
        Self {
            level: vec![0; MAX_SEGMENTS],
        }
    }
}

impl Lcd {
    /// Advance by [`CLOCKS_PER_UPDATE`].
    pub fn update(&mut self, driven: &SegmentBits, response: Response) {
        let max = response.on + response.off;
        for (i, level) in self.level.iter_mut().enumerate() {
            *level = if driven[i / 64] >> (i % 64) & 1 != 0 {
                (*level + 1).min(max)
            } else {
                level.saturating_sub(1)
            };
        }
    }

    pub fn visible(&self, response: Response) -> SegmentBits {
        let mut bits = SegmentBits::default();
        for (i, level) in self.level.iter().enumerate().take(MAX_SEGMENTS) {
            bits[i / 64] |= u64::from(*level >= response.on) << (i % 64);
        }
        bits
    }

    pub fn is_valid(&self) -> bool {
        self.level.len() == MAX_SEGMENTS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_appear_and_fade_with_delay() {
        let response = Response::default();
        let mut lcd = Lcd::default();
        let on = [0, 1, 0, 0];
        for _ in 0..7 {
            lcd.update(&on, response);
        }
        assert_eq!(lcd.visible(response), [0; 4]);
        lcd.update(&on, response);
        assert_eq!(lcd.visible(response), on);
        for _ in 0..100 {
            lcd.update(&on, response);
        }
        for _ in 0..17 {
            lcd.update(&[0; 4], response);
        }
        assert_eq!(lcd.visible(response), on);
        lcd.update(&[0; 4], response);
        assert_eq!(lcd.visible(response), [0; 4]);
    }
}
