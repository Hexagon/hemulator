//! Keyboard: a matrix of 11 rows with 8 keys

use emu_core::key_matrix::Key;

/// Keys by USB HID usage, which are also the SDL scancodes. The positions are the
/// same on all MSX keyboards, only the legends differ. These are the places of
/// the international one, with the special keys where they are easy to find.
pub const KEYS: [Key; 94] = [
    // A-Z
    (4, (2, 6)),
    (5, (2, 7)),
    (6, (3, 0)),
    (7, (3, 1)),
    (8, (3, 2)),
    (9, (3, 3)),
    (10, (3, 4)),
    (11, (3, 5)),
    (12, (3, 6)),
    (13, (3, 7)),
    (14, (4, 0)),
    (15, (4, 1)),
    (16, (4, 2)),
    (17, (4, 3)),
    (18, (4, 4)),
    (19, (4, 5)),
    (20, (4, 6)),
    (21, (4, 7)),
    (22, (5, 0)),
    (23, (5, 1)),
    (24, (5, 2)),
    (25, (5, 3)),
    (26, (5, 4)),
    (27, (5, 5)),
    (28, (5, 6)),
    (29, (5, 7)),
    // 1-9, 0
    (30, (0, 1)),
    (31, (0, 2)),
    (32, (0, 3)),
    (33, (0, 4)),
    (34, (0, 5)),
    (35, (0, 6)),
    (36, (0, 7)),
    (37, (1, 0)),
    (38, (1, 1)),
    (39, (0, 0)),
    (40, (7, 7)), // Enter: RETURN
    (41, (7, 2)), // Escape
    (42, (7, 5)), // Backspace: BS
    (43, (7, 3)), // Tab
    (44, (8, 0)), // Space
    (45, (1, 2)), // -
    (46, (1, 3)), // =
    (47, (1, 5)), // [
    (48, (1, 6)), // ]
    (49, (1, 4)), // \
    (50, (1, 4)), // Key left of Enter on ISO keyboards: \
    (51, (1, 7)), // ;
    (52, (2, 0)), // '
    (53, (2, 1)), // `
    (54, (2, 2)), // ,
    (55, (2, 3)), // .
    (56, (2, 4)), // /
    (57, (6, 3)), // Caps Lock: CAPS
    (58, (6, 5)), // F1-F5
    (59, (6, 6)),
    (60, (6, 7)),
    (61, (7, 0)),
    (62, (7, 1)),
    (72, (7, 4)), // Pause: STOP
    (73, (8, 2)), // Insert: INS
    (74, (8, 1)), // Home: CLS/HOME
    (75, (7, 6)), // Page Up: SELECT
    (76, (8, 3)), // Delete: DEL
    (77, (7, 6)), // End: SELECT
    (78, (7, 4)), // Page Down: STOP
    (79, (8, 7)), // Right
    (80, (8, 4)), // Left
    (81, (8, 6)), // Down
    (82, (8, 5)), // Up
    // Keypad
    (84, (9, 2)),  // /
    (85, (9, 0)),  // *
    (86, (10, 5)), // -
    (87, (9, 1)),  // +
    (88, (7, 7)),  // Enter: RETURN
    (89, (9, 4)),  // 1
    (90, (9, 5)),
    (91, (9, 6)),
    (92, (9, 7)),
    (93, (10, 0)),
    (94, (10, 1)),
    (95, (10, 2)),
    (96, (10, 3)),
    (97, (10, 4)),
    (98, (9, 3)),   // 0
    (99, (10, 7)),  // .
    (100, (2, 5)),  // Key next to left Shift on ISO keyboards: dead key
    (133, (10, 6)), // Keypad comma
    (224, (6, 1)),  // Left Ctrl: CTRL
    (225, (6, 0)),  // Left Shift
    (226, (6, 2)),  // Left Alt: GRAPH
    (228, (2, 5)),  // Right Ctrl: dead key
    (229, (6, 0)),  // Right Shift
    (230, (6, 4)),  // Right Alt: CODE or KANA
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_key_can_be_typed() {
        let positions: BTreeSet<_> = KEYS.iter().map(|(_, position)| *position).collect();
        let all: BTreeSet<_> = (0..11)
            .flat_map(|row| (0..8).map(move |c| (row, c)))
            .collect();
        assert_eq!(positions, all);
    }
}
