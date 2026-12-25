//! Keyboard matrix and control ports, as seen by CIA 1
//!
//! The keyboard is a matrix of 8 by 8 contacts between the two ports of
//! CIA 1. Joystick 2 is connected to port A as well, and joystick 1 to
//! port B, which is why it "types". RESTORE is wired to the NMI line.

use crate::controller::{parallel, ControlPort, OPEN};

/// Contact of a key: port A line and port B line
type Contact = (u8, u8);

const LEFT_SHIFT: Contact = (1, 7);
const RIGHT_SHIFT: Contact = (6, 4);

/// Characters on the keys without SHIFT, by port A and port B line. Other keys
/// are spaces.
const CHARACTERS: [&str; 8] = [
    " \n      ",
    "3WA4ZSE ",
    "5RD6CFTX",
    "7YG8BHUV",
    "9IJ0MKON",
    "+PL-.:@,",
    " *;  =^/",
    "1_ 2  Q ",
];
const SPACE: Contact = (7, 4);
/// Characters with SHIFT, and the key's character without it
const SHIFTED: [(char, char); 13] = [
    ('!', '1'),
    ('"', '2'),
    ('#', '3'),
    ('$', '4'),
    ('%', '5'),
    ('&', '6'),
    ('\'', '7'),
    ('(', '8'),
    (')', '9'),
    ('<', ','),
    ('>', '.'),
    ('?', '/'),
    ('[', ':'),
];

/// Contacts to close for typing a character, or `None` if no key has it
pub fn keys_for_char(c: char) -> Option<Vec<Contact>> {
    if c == ' ' {
        return Some(vec![SPACE]);
    }
    let find = |c: char| {
        CHARACTERS.iter().enumerate().find_map(|(column, keys)| {
            let row = keys.chars().position(|k| k == c && k != ' ')?;
            Some((column as u8, row as u8))
        })
    };
    let c = c.to_ascii_uppercase();
    match SHIFTED.iter().find(|(shifted, _)| *shifted == c) {
        Some(&(_, key)) => Some(vec![LEFT_SHIFT, find(key)?]),
        None => Some(vec![find(c)?]),
    }
}

/// USB HID usage (and SDL scancode) of the key used as RESTORE: Page Up
const RESTORE: u32 = 75;

/// Not a key of the host but a second button of a controller, which presses
/// the space bar
pub const SPACE_BUTTON: u32 = 0x1_0000;
/// USB HID usage of the key used as RUN/STOP: Escape
pub const RUN_STOP: u32 = 41;

/// Keys by USB HID usage, which are also the SDL scancodes. Keys are where
/// they are on the C64. The flag tells that SHIFT goes with the key, for keys
/// that the C64 does not have.
const KEYS: &[(u32, Contact, bool)] = &[
    // A to Z
    (4, (1, 2), false),
    (5, (3, 4), false),
    (6, (2, 4), false),
    (7, (2, 2), false),
    (8, (1, 6), false),
    (9, (2, 5), false),
    (10, (3, 2), false),
    (11, (3, 5), false),
    (12, (4, 1), false),
    (13, (4, 2), false),
    (14, (4, 5), false),
    (15, (5, 2), false),
    (16, (4, 4), false),
    (17, (4, 7), false),
    (18, (4, 6), false),
    (19, (5, 1), false),
    (20, (7, 6), false),
    (21, (2, 1), false),
    (22, (1, 5), false),
    (23, (2, 6), false),
    (24, (3, 6), false),
    (25, (3, 7), false),
    (26, (1, 1), false),
    (27, (2, 7), false),
    (28, (3, 1), false),
    (29, (1, 4), false),
    // 1 to 9 and 0
    (30, (7, 0), false),
    (31, (7, 3), false),
    (32, (1, 0), false),
    (33, (1, 3), false),
    (34, (2, 0), false),
    (35, (2, 3), false),
    (36, (3, 0), false),
    (37, (3, 3), false),
    (38, (4, 0), false),
    (39, (4, 3), false),
    (40, (0, 1), false), // Enter: RETURN
    (88, (0, 1), false), // Enter on the number pad
    (41, (7, 7), false), // Escape: RUN/STOP
    (42, (0, 0), false), // Backspace: DEL
    (43, (7, 2), false), // Tab: CTRL
    (44, SPACE, false),
    (SPACE_BUTTON, SPACE, false),
    (45, (5, 0), false),  // Right of 0: +
    (46, (5, 3), false),  // Then: -
    (47, (5, 6), false),  // Right of P: @
    (48, (6, 1), false),  // Then: *
    (49, (6, 5), false),  // Left of or above Enter: =
    (50, (6, 5), false),  // The same key on ISO keyboards
    (51, (5, 5), false),  // Right of L: colon
    (52, (6, 2), false),  // Then: semicolon
    (53, (7, 1), false),  // Left of 1: arrow left
    (54, (5, 7), false),  // Comma
    (55, (5, 4), false),  // Period
    (56, (6, 7), false),  // Slash
    (100, (6, 0), false), // Right of the left SHIFT on ISO keyboards: pound
    (73, (6, 0), false),  // Insert: pound
    (76, (6, 6), false),  // Delete: arrow up
    (77, (6, 5), false),  // End: =
    (74, (6, 3), false),  // Home: CLR/HOME
    // F1 to F8
    (58, (0, 4), false),
    (59, (0, 4), true),
    (60, (0, 5), false),
    (61, (0, 5), true),
    (62, (0, 6), false),
    (63, (0, 6), true),
    (64, (0, 3), false),
    (65, (0, 3), true),
    // Cursor right, left, down, up
    (79, (0, 2), false),
    (80, (0, 2), true),
    (81, (0, 7), false),
    (82, (0, 7), true),
    (224, (7, 5), false), // Left Ctrl: Commodore key
    (225, LEFT_SHIFT, false),
    (229, RIGHT_SHIFT, false),
];

/// Contacts and switches; nothing here is part of save states.
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    /// Pressed keys: a bit for every port B line, by port A line
    keys: [u8; 8],
    /// Controllers in ports 1 and 2
    pub ports: [ControlPort; 2],
    pub restore: bool,
    /// Keys of the host's keyboard that are down, by USB HID usage
    pressed: Vec<u32>,
}

impl Inputs {
    /// Press or release the key between port A line `column` and port B line
    /// `row`.
    pub fn set_key(&mut self, column: u8, row: u8, pressed: bool) {
        let keys = &mut self.keys[column as usize & 7];
        if pressed {
            *keys |= 1 << (row & 7);
        } else {
            *keys &= !(1 << (row & 7));
        }
    }

    /// Press or release the key that belongs to a key of the host's keyboard,
    /// given by its USB HID usage (the SDL scancode).
    pub fn key_event(&mut self, usage: u32, pressed: bool) {
        self.pressed.retain(|&u| u != usage);
        if pressed {
            self.pressed.push(usage);
        }
        self.keys = [0; 8];
        for usage in std::mem::take(&mut self.pressed) {
            if let Some(&(_, (column, row), shift)) = KEYS.iter().find(|k| k.0 == usage) {
                self.set_key(column, row, true);
                if shift {
                    self.set_key(LEFT_SHIFT.0, LEFT_SHIFT.1, true);
                }
            }
            self.pressed.push(usage);
        }
        self.restore = self.pressed.contains(&RESTORE);
    }

    pub fn release_all_keys(&mut self) {
        self.pressed.clear();
        self.keys = [0; 8];
        self.restore = false;
    }

    /// What the SID's potentiometer inputs are connected to, given the levels
    /// that CIA 1 has on port A
    pub fn pots(&self, port_a: u8) -> [u8; 2] {
        let port = |n: usize| match port_a >> (6 + n) & 1 {
            0 => [OPEN; 2],
            _ => self.ports[n].pots(),
        };
        let (first, second) = (port(0), port(1));
        std::array::from_fn(|axis| parallel(first[axis], second[axis]))
    }

    /// Levels on the lines of ports A and B, given what CIA 1 drives. A
    /// pressed key connects two lines, and a low level wins.
    pub fn levels(&self, port_a: u8, port_b: u8) -> (u8, u8) {
        let mut a = port_a & !(self.ports[1].switches & 0x1F);
        let mut b = port_b & !(self.ports[0].switches & 0x1F);
        if self.keys == [0; 8] {
            return (a, b);
        }
        // Several keys can connect lines through each other ("ghosting")
        loop {
            let before = (a, b);
            for (column, &rows) in self.keys.iter().enumerate() {
                if rows == 0 {
                    continue;
                }
                if a >> column & 1 == 0 {
                    b &= !rows;
                } else if !b & rows != 0 {
                    a &= !(1 << column);
                    b &= !rows;
                }
            }
            if (a, b) == before {
                return before;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::ControllerKind;

    #[test]
    fn host_keys() {
        let mut inputs = Inputs::default();
        // Cursor up is a shifted key
        inputs.key_event(82, true);
        assert_eq!(inputs.keys, [0x80, 0x80, 0, 0, 0, 0, 0, 0]);
        inputs.key_event(4, true);
        inputs.key_event(82, false);
        assert_eq!(inputs.keys, [0, 0x04, 0, 0, 0, 0, 0, 0]);
        inputs.key_event(RESTORE, true);
        assert!(inputs.restore);
        inputs.release_all_keys();
        assert!(!inputs.restore && inputs.keys == [0; 8]);
    }

    #[test]
    fn every_key_can_be_typed() {
        let mut matrix = [0u8; 8];
        for (_, (column, row), _) in KEYS.iter().copied() {
            matrix[column as usize] |= 1 << row;
        }
        assert_eq!(matrix, [0xFF; 8]);
        // Letters and digits agree with the table of characters
        for (usage, contact, _) in KEYS.iter().copied().filter(|k| k.0 < 40) {
            let c = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890"[usage as usize - 4];
            assert_eq!(keys_for_char(c as char), Some(vec![contact]));
        }
        assert_eq!(keys_for_char('"'), Some(vec![LEFT_SHIFT, (7, 3)]));
        assert_eq!(keys_for_char('\t'), None);
    }

    #[test]
    fn scanning_and_ghosting() {
        let mut inputs = Inputs::default();
        inputs.set_key(1, 2, true);
        assert_eq!(inputs.levels(0xFD, 0xFF), (0xFD, 0xFB));
        assert_eq!(inputs.levels(0xFE, 0xFF), (0xFE, 0xFF));
        // The other way round
        assert_eq!(inputs.levels(0xFF, 0xFB), (0xFD, 0xFB));
        // Three corners of a rectangle close the fourth
        inputs.set_key(1, 5, true);
        inputs.set_key(6, 2, true);
        assert_eq!(inputs.levels(0xBF, 0xFF).1, 0xDB);
        inputs.release_all_keys();
        inputs.ports[0].switches = 0x10;
        inputs.ports[1].switches = 0x01;
        assert_eq!(inputs.levels(0xFF, 0xFF), (0xFE, 0xEF));
    }

    #[test]
    fn port_a_selects_the_paddles() {
        let mut inputs = Inputs::default();
        inputs.ports[1].set_kind(ControllerKind::Paddles);
        inputs.ports[1].turn_paddle(0, 1.0);
        assert_eq!(inputs.pots(0x3F), [OPEN; 2]);
        assert_eq!(inputs.pots(0x7F), [OPEN; 2]);
        assert_eq!(inputs.pots(0xBF), [0, 127]);
        assert_eq!(inputs.pots(0xFF), [0, 127]);
    }
}
