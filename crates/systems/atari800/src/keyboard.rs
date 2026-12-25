//! Keyboard of the computers

use emu_core::apu::pokey;
use emu_core::key_matrix::{Key, KeyMatrix};

/// Keys by USB HID usage, which are also the SDL scancodes, with POKEY's scan
/// code as row and column. A key of the host does what is printed on it. The keys
/// that the Atari has in other places, `<`, `>`, `+` and `*`, are on brackets,
/// apostrophe and backslash.
const KEYS: [Key; 61] = [
    // A-Z
    (4, code(63)),
    (5, code(21)),
    (6, code(18)),
    (7, code(58)),
    (8, code(42)),
    (9, code(56)),
    (10, code(61)),
    (11, code(57)),
    (12, code(13)),
    (13, code(1)),
    (14, code(5)),
    (15, code(0)),
    (16, code(37)),
    (17, code(35)),
    (18, code(8)),
    (19, code(10)),
    (20, code(47)),
    (21, code(40)),
    (22, code(62)),
    (23, code(45)),
    (24, code(11)),
    (25, code(16)),
    (26, code(46)),
    (27, code(22)),
    (28, code(43)),
    (29, code(23)),
    // 1-9, 0
    (30, code(31)),
    (31, code(30)),
    (32, code(26)),
    (33, code(24)),
    (34, code(29)),
    (35, code(27)),
    (36, code(51)),
    (37, code(53)),
    (38, code(48)),
    (39, code(50)),
    (40, code(12)),     // Enter: Return
    (41, code(28)),     // Escape
    (42, code(52)),     // Backspace: Delete
    (43, code(44)),     // Tab
    (44, code(33)),     // Space
    (45, code(14)),     // -
    (46, code(15)),     // =
    (47, code(54)),     // [: <
    (48, code(55)),     // ]: >
    (49, code(7)),      // \: *
    (50, code(7)),      // Key left of Enter on ISO keyboards: *
    (51, code(2)),      // ;
    (52, code(6)),      // ': +
    (53, code(39)),     // `: inverse video
    (54, code(32)),     // ,
    (55, code(34)),     // .
    (56, code(38)),     // /
    (57, code(60)),     // Caps Lock
    (HELP, code(17)),   // F6: Help
    (88, code(12)),     // Enter of the keypad
    (RIGHT, code(7)),   // Control and *
    (LEFT, code(6)),    // Control and +
    (DOWN, code(15)),   // Control and =
    (UP, code(14)),     // Control and -
    (INSERT, code(55)), // Control and >
];

const fn code(scan: u8) -> (u8, u8) {
    (scan >> 3, scan & 7)
}

const F2: u32 = 59;
const F3: u32 = 60;
const F4: u32 = 61;
pub const RESET: u32 = 62; // F5
const HELP: u32 = 63; // F6
const BREAK: [u32; 2] = [64, 72]; // F7 and Pause
const INSERT: u32 = 73;
const RIGHT: u32 = 79;
const LEFT: u32 = 80;
const DOWN: u32 = 81;
const UP: u32 = 82;
const LEFT_CONTROL: u32 = 224;
const SHIFT: [u32; 2] = [225, 229];

/// Console keys, as GTIA has them in CONSOL
pub const START: u8 = 1;
pub const SELECT: u8 = 2;
pub const OPTION: u8 = 4;

/// Scan code of the Return key
const RETURN: u64 = 1 << 12;

#[derive(Debug, Clone)]
pub struct Keyboard {
    matrix: KeyMatrix,
    /// Return is pressed for the user, to start a tape
    pub press_return: bool,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            matrix: KeyMatrix::new(&KEYS),
            press_return: false,
        }
    }
}

impl Keyboard {
    pub fn key_event(&mut self, usage: u32, pressed: bool) {
        self.matrix.key_event(usage, pressed);
    }

    pub fn release_all(&mut self) {
        self.matrix.release_all();
    }

    /// The keys that POKEY finds
    pub fn keys(&self) -> pokey::KeyMatrix {
        let any = |usages: &[u32]| usages.iter().any(|&u| self.matrix.is_pressed(u));
        let rows = (0..8).map(|row| (self.matrix.row(row) as u64) << (8 * row));
        let mut keys = rows.fold(0, |keys, row| keys | row);
        if self.press_return {
            keys |= RETURN;
        }
        pokey::KeyMatrix {
            keys,
            control: any(&[LEFT_CONTROL, RIGHT, LEFT, DOWN, UP, INSERT]),
            shift: any(&SHIFT),
            brk: any(&BREAK),
        }
    }

    /// Start, Select and Option
    pub fn console_keys(&self) -> u8 {
        [(F4, START), (F3, SELECT), (F2, OPTION)]
            .into_iter()
            .filter(|&(usage, _)| self.matrix.is_pressed(usage))
            .fold(0, |keys, (_, key)| keys | key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_their_scan_codes() {
        let mut keyboard = Keyboard::default();
        keyboard.key_event(4, true);
        assert_eq!(keyboard.keys().keys, 1 << 63);
        keyboard.key_event(4, false);
        keyboard.key_event(UP, true);
        let keys = keyboard.keys();
        assert!(keys.control && !keys.shift);
        assert_eq!(keys.keys, 1 << 14);
        keyboard.release_all();
        keyboard.key_event(F4, true);
        keyboard.key_event(F2, true);
        assert_eq!(keyboard.console_keys(), START | OPTION);
        assert_eq!(keyboard.keys(), pokey::KeyMatrix::default());
    }
}
