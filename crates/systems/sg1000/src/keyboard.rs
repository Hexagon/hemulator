//! SC-3000 keyboard (also the SK-1100 keyboard for the SG-1000 II)
//!
//! 64 keys in a matrix of 7 rows and 12 columns. The eighth row holds the two
//! joysticks. RESET is not part of the matrix: it is wired to the Z80 NMI.

use emu_core::key_matrix::{Key, KeyMatrix};

/// USB HID usage (and SDL scancode) of the key used as RESET: Pause
const RESET_USAGE: u32 = 72;

/// Keys by USB HID usage, which are also the SDL scancodes. Keys that exist on
/// both keyboards have the same legend, the others are placed where they are
/// easy to find. Columns 0-7 are on PPI port A, 8-11 on port B.
const KEYS: [Key; 68] = [
    // A-Z
    (4, (0, 2)),
    (5, (4, 3)),
    (6, (2, 3)),
    (7, (2, 2)),
    (8, (2, 1)),
    (9, (3, 2)),
    (10, (4, 2)),
    (11, (5, 2)),
    (12, (0, 7)),
    (13, (6, 2)),
    (14, (0, 6)),
    (15, (1, 6)),
    (16, (6, 3)),
    (17, (5, 3)),
    (18, (1, 7)),
    (19, (2, 7)),
    (20, (0, 1)),
    (21, (3, 1)),
    (22, (1, 2)),
    (23, (4, 1)),
    (24, (6, 1)),
    (25, (3, 3)),
    (26, (1, 1)),
    (27, (1, 3)),
    (28, (5, 1)),
    (29, (0, 3)),
    // 1-9, 0
    (30, (0, 0)),
    (31, (1, 0)),
    (32, (2, 0)),
    (33, (3, 0)),
    (34, (4, 0)),
    (35, (5, 0)),
    (36, (6, 0)),
    (37, (0, 8)),
    (38, (1, 8)),
    (39, (2, 8)),
    (40, (5, 6)),   // Enter: CR
    (41, (6, 8)),   // Escape: BREAK
    (42, (3, 4)),   // Backspace: INS/DEL
    (43, (5, 11)),  // Tab: FUNC
    (44, (1, 4)),   // Space
    (45, (3, 8)),   // -
    (46, (4, 8)),   // = : ^
    (47, (3, 7)),   // [ : @
    (48, (4, 7)),   // ] : [
    (49, (4, 6)),   // \ : ]
    (50, (4, 6)),   // Key left of Enter on ISO keyboards: ]
    (51, (2, 6)),   // ;
    (52, (3, 6)),   // ' : :
    (53, (5, 8)),   // ` : yen
    (54, (0, 5)),   // ,
    (55, (1, 5)),   // .
    (56, (2, 5)),   // /
    (73, (3, 4)),   // Insert: INS/DEL
    (74, (2, 4)),   // Home: HOME/CLR
    (75, (3, 5)),   // Page Up: pi
    (76, (3, 4)),   // Delete: INS/DEL
    (78, (0, 4)),   // Page Down: ENG DIER'S
    (79, (6, 5)),   // Right
    (80, (5, 5)),   // Left
    (81, (4, 5)),   // Down
    (82, (6, 6)),   // Up
    (100, (5, 8)),  // Key next to left Shift on ISO keyboards: yen
    (224, (6, 10)), // Left Ctrl: CTRL
    (225, (6, 11)), // Left Shift
    (226, (6, 9)),  // Left Alt: GRAPH
    (228, (6, 10)), // Right Ctrl: CTRL
    (229, (6, 11)), // Right Shift
];

/// Pressed keys
#[derive(Debug, Clone)]
pub struct Keyboard(KeyMatrix);

impl Default for Keyboard {
    fn default() -> Self {
        Self(KeyMatrix::new(&KEYS))
    }
}

impl Keyboard {
    /// Press or release a key, given by its USB HID usage
    pub fn key_event(&mut self, usage: u32, pressed: bool) {
        self.0.key_event(usage, pressed);
    }

    pub fn release_all(&mut self) {
        self.0.release_all();
    }

    /// The RESET key is down
    pub fn reset_pressed(&self) -> bool {
        self.0.is_pressed(RESET_USAGE)
    }

    /// Columns of a matrix row, active low
    pub fn row(&self, row: u8) -> u16 {
        0x0FFF & !self.0.row(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_pull_their_column_low() {
        let mut keyboard = Keyboard::default();
        keyboard.key_event(4, true); // A
        keyboard.key_event(225, true); // Shift
        assert_eq!(keyboard.row(0), 0x0FFF & !0x004);
        assert_eq!(keyboard.row(6), 0x0FFF & !0x800);
        assert_eq!(keyboard.row(1), 0x0FFF);
        keyboard.key_event(4, false);
        assert_eq!(keyboard.row(0), 0x0FFF);
        keyboard.release_all();
        assert_eq!(keyboard.row(6), 0x0FFF);
    }

    #[test]
    fn two_host_keys_on_one_position() {
        let mut keyboard = Keyboard::default();
        keyboard.key_event(225, true);
        keyboard.key_event(229, true);
        keyboard.key_event(225, false);
        assert_eq!(keyboard.row(6), 0x0FFF & !0x800);
    }

    #[test]
    fn every_key_of_the_matrix_can_be_typed() {
        // Columns in use per row
        let expected = [0x1FF, 0x1FF, 0x1FF, 0x1FF, 0x1EF, 0x96F, 0xF6F];
        for (row, columns) in expected.into_iter().enumerate() {
            let mapped = KEYS
                .iter()
                .filter(|(_, (r, _))| *r as usize == row)
                .fold(0u16, |m, (_, (_, column))| m | 1 << column);
            assert_eq!(mapped, columns, "row {row}");
        }
    }

    #[test]
    fn reset_is_not_in_the_matrix() {
        let mut keyboard = Keyboard::default();
        keyboard.key_event(RESET_USAGE, true);
        assert!(keyboard.reset_pressed());
        assert!((0..7).all(|row| keyboard.row(row) == 0x0FFF));
    }
}
