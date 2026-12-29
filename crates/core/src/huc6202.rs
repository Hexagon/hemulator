//! HuC6202 video priority controller (VPC) of the SuperGrafx
//!
//! The SuperGrafx has two video chips. This one chooses between their dots, in up to
//! four areas of the picture with rules of their own, and tells which of the two chips
//! the instructions `ST0`, `ST1` and `ST2` write to.

use crate::huc6270::{BORDER, SPRITE};
use serde::{Deserialize, Serialize};

/// HuC6202 state
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Vpc {
    /// Rules of the four areas, four bits each
    rules: [u8; 2],
    /// Width of the two windows, 64 for the left edge of the picture
    windows: [u16; 2],
    /// The second chip is the one that `ST0` to `ST2` write to.
    second: bool,
}

impl Default for Vpc {
    fn default() -> Self {
        Self {
            rules: [0x11; 2],
            windows: [0; 2],
            second: false,
        }
    }
}

impl Vpc {
    /// Which chip `ST0` to `ST2` write to
    pub fn target(&self) -> usize {
        self.second as usize
    }

    pub fn read(&self, address: u8) -> u8 {
        match address & 7 {
            n @ (0 | 1) => self.rules[n as usize],
            n @ 2..=5 => self.windows[(n as usize - 2) / 2].to_le_bytes()[n as usize & 1],
            _ => 0,
        }
    }

    pub fn write(&mut self, address: u8, val: u8) {
        match address & 7 {
            n @ (0 | 1) => self.rules[n as usize] = val,
            n @ 2..=5 => {
                let window = &mut self.windows[(n as usize - 2) / 2];
                let mut bytes = window.to_le_bytes();
                bytes[n as usize & 1] = val;
                *window = u16::from_le_bytes(bytes) & 0x3FF;
            }
            6 => self.second = val & 1 != 0,
            _ => {}
        }
    }

    /// Choose between the dots of both chips at position `x` of the picture.
    pub fn choose(&self, x: u16, [first, second]: [u16; 2]) -> u16 {
        let is_inside = |window: u16| x + 64 < window;
        let rule = match self.windows.map(is_inside) {
            [true, true] => self.rules[0],
            [false, true] => self.rules[0] >> 4,
            [true, false] => self.rules[1],
            [false, false] => self.rules[1] >> 4,
        };
        let is_opaque = |color: u16| color & 0xF != 0;
        let is_sprite = |color: u16| color & SPRITE != 0;
        match rule & 3 {
            0 => 0,
            // Seen alone, the first chip does not show the border colour in the picture.
            1 if first == BORDER => 0,
            1 => first,
            2 => second,
            _ => {
                let second_wins = is_opaque(second)
                    && match rule >> 2 & 3 {
                        // Sprites of the second chip are over the background of the first,
                        1 => is_sprite(second) && !is_sprite(first),
                        // or its background is over the sprites of the first.
                        2 => is_sprite(first) && !is_sprite(second),
                        _ => false,
                    };
                if is_opaque(first) && !second_wins {
                    first
                } else {
                    second
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BACKGROUND: u16 = 0x012;
    const SPRITE_DOT: u16 = 0x123;

    #[test]
    fn rules() {
        let mut vpc = Vpc::default();
        assert_eq!(vpc.choose(0, [BACKGROUND, SPRITE_DOT]), BACKGROUND);
        let mut choose = |rule: u8, dots: [u16; 2]| {
            vpc.write(1, rule << 4);
            vpc.choose(100, dots)
        };
        assert_eq!(choose(0, [BACKGROUND, SPRITE_DOT]), 0);
        assert_eq!(choose(2, [BACKGROUND, SPRITE_DOT]), SPRITE_DOT);
        assert_eq!(choose(3, [BACKGROUND, SPRITE_DOT]), BACKGROUND);
        assert_eq!(choose(3, [BORDER, BACKGROUND]), BACKGROUND);
        assert_eq!(choose(1, [BORDER, BACKGROUND]), 0);
        assert_eq!(choose(2, [BACKGROUND, BORDER]), BORDER);
        assert_eq!(choose(7, [BACKGROUND, SPRITE_DOT]), SPRITE_DOT);
        assert_eq!(choose(7, [SPRITE_DOT, 0x134]), SPRITE_DOT);
        assert_eq!(choose(11, [SPRITE_DOT, BACKGROUND]), BACKGROUND);
        assert_eq!(choose(11, [BACKGROUND, SPRITE_DOT]), BACKGROUND);
    }

    #[test]
    fn windows() {
        let mut vpc = Vpc::default();
        // The first is 100 dots wide and the second 50. Only the area of both shows
        // the second chip.
        for (address, val) in [(2, 164), (4, 114), (0, 0x12), (1, 0x11)] {
            vpc.write(address, val);
        }
        assert_eq!(vpc.read(2), 164);
        let dots = [BACKGROUND, SPRITE_DOT];
        assert_eq!(vpc.choose(49, dots), SPRITE_DOT);
        assert_eq!(vpc.choose(50, dots), BACKGROUND);
        assert_eq!(vpc.choose(100, dots), BACKGROUND);
        vpc.write(6, 1);
        assert_eq!(vpc.target(), 1);
    }
}
