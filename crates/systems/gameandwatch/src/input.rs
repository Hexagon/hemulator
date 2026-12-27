//! Buttons and the input matrix that connects them to the chip.

use crate::cpu::Pins;

/// Buttons found on the handhelds, as bits of the value passed to
/// [`set_buttons`](crate::GameAndWatchSystem::set_buttons).
pub mod buttons {
    pub const LEFT: u32 = 1 << 0;
    pub const UP: u32 = 1 << 1;
    pub const RIGHT: u32 = 1 << 2;
    pub const DOWN: u32 = 1 << 3;
    /// Action buttons
    pub const A: u32 = 1 << 4;
    pub const B: u32 = 1 << 5;
    pub const C: u32 = 1 << 6;
    pub const TIME: u32 = 1 << 7;
    pub const GAME_A: u32 = 1 << 8;
    pub const GAME_B: u32 = 1 << 9;
    pub const ALARM: u32 = 1 << 10;
    /// Reset button in the battery compartment
    pub const ACL: u32 = 1 << 11;

    // Models with one up/down pair under each thumb
    pub const LEFT_UP: u32 = 1 << 12;
    pub const LEFT_DOWN: u32 = 1 << 13;
    pub const RIGHT_UP: u32 = 1 << 14;
    pub const RIGHT_DOWN: u32 = 1 << 15;

    // Second player of the Micro Vs. System
    pub const P2_LEFT: u32 = 1 << 16;
    pub const P2_UP: u32 = 1 << 17;
    pub const P2_RIGHT: u32 = 1 << 18;
    pub const P2_DOWN: u32 = 1 << 19;
    pub const P2_A: u32 = 1 << 20;

    /// A fourth action button, on some handhelds by Tiger
    pub const D: u32 = 1 << 21;
}

/// One switch between a select line (or ground) and an input pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    /// The switch closes when any of these buttons is held.
    buttons: u32,
    /// Pin level while the switch is open.
    idle: bool,
}

/// Not connected, reads low.
pub const NC: Key = Key {
    buttons: 0,
    idle: false,
};

/// Not connected but pulled up, or tied high.
pub const HIGH: Key = Key {
    buttons: 0,
    idle: true,
};

/// A key that pulls the pin high.
pub const fn key(buttons: u32) -> Key {
    Key {
        buttons,
        idle: false,
    }
}

/// A key that pulls the pin low.
pub const fn low(buttons: u32) -> Key {
    Key {
        buttons,
        idle: true,
    }
}

impl Key {
    fn level(self, held: u32) -> bool {
        self.idle != (self.buttons & held != 0)
    }
}

/// How the buttons of a handheld are wired to the chip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matrix {
    /// Keys on K1-K4 for every select line.
    pub rows: Vec<[Key; 4]>,
    /// A row that is wired to ground and therefore always selected.
    pub fixed_row: Option<usize>,
    pub ba: Key,
    pub b: Key,
    /// Lowest bit of the select port that drives a row. On SM5A boards the
    /// first R pin is the buzzer.
    pub select_shift: u8,
}

impl Default for Matrix {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            fixed_row: None,
            ba: HIGH,
            b: HIGH,
            select_shift: 0,
        }
    }
}

/// A key matrix together with the buttons that are held.
pub struct HeldButtons<'a> {
    pub matrix: &'a Matrix,
    pub held: u32,
}

impl Pins for HeldButtons<'_> {
    fn read_k(&self, select: u8) -> u8 {
        if self.held == 0 && self.matrix.rows.is_empty() {
            return 0;
        }
        let select = select >> self.matrix.select_shift;
        let mut value = 0;
        for (i, row) in self.matrix.rows.iter().enumerate() {
            if select >> i & 1 != 0 || self.matrix.fixed_row == Some(i) {
                for (bit, key) in row.iter().enumerate() {
                    value |= u8::from(key.level(self.held)) << bit;
                }
            }
        }
        value
    }

    fn read_ba(&self) -> bool {
        self.matrix.ba.level(self.held)
    }

    fn read_b(&self) -> bool {
        self.matrix.b.level(self.held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_selected_and_combined() {
        let matrix = Matrix {
            rows: vec![
                [key(buttons::LEFT), NC, NC, NC],
                [NC, key(buttons::RIGHT), HIGH, NC],
                [NC, NC, NC, key(buttons::TIME)],
            ],
            fixed_row: Some(2),
            ba: low(buttons::UP),
            b: key(buttons::DOWN),
            select_shift: 1,
        };
        let pins = |held| HeldButtons {
            matrix: &matrix,
            held,
        };
        let both = pins(buttons::LEFT | buttons::RIGHT);
        assert_eq!(both.read_k(0b000), 0);
        assert_eq!(both.read_k(0b001), 0, "R1 is the buzzer");
        assert_eq!(both.read_k(0b010), 0b0001);
        assert_eq!(both.read_k(0b100), 0b0110);
        assert_eq!(both.read_k(0b110), 0b0111);
        assert_eq!(pins(buttons::TIME).read_k(0), 0b1000);
        assert!(both.read_ba() && !both.read_b());
        let other = pins(buttons::UP | buttons::DOWN);
        assert!(!other.read_ba() && other.read_b());
    }

    #[test]
    fn unconnected_pins_read_high() {
        let matrix = Matrix::default();
        let pins = HeldButtons {
            matrix: &matrix,
            held: u32::MAX,
        };
        assert!(pins.read_ba() && pins.read_b());
        assert_eq!(pins.read_k(0xFF), 0);
    }
}
