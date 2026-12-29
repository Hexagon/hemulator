//! PC/AT BIOS keyboard handling: the scan code translation done by INT 09h
//!
//! This is the part of the IBM PC/AT (MF-II enhanced keyboard) BIOS that turns
//! scan code set 1 bytes from the keyboard controller into the 16-bit
//! keystrokes (scan code in the high byte, character in the low byte) that
//! INT 16h hands out, and that keeps the shift and lock state in the BIOS
//! Data Area.
//!
//! All state lives in the BIOS Data Area, exactly where a real BIOS keeps it,
//! so that resident keyboard drivers such as KEYB (MS-DOS, PC DOS, FreeDOS,
//! DR-DOS) can read and change it. Those drivers are what implement national
//! layouts (Swedish, German, French, ...): the BIOS itself only knows the US
//! layout, as on real hardware.
//!
//! Keystroke encoding conventions (shared with INT 16h):
//! - Keys of the grey cursor block and the extended keypad keys carry `E0h`
//!   as their character (`48E0h` for grey Up, `E00Dh` for keypad Enter).
//!   INT 16h functions 00h/01h turn these into their XT forms.
//! - Keystrokes that only exist on the enhanced keyboard (F11, Alt+Esc,
//!   Ctrl+Up, keypad 5 without Num Lock, ...) carry `F0h` as their character.
//!   INT 16h functions 00h/01h discard them, 10h/11h return them with a
//!   character of 00h. This is the convention used by AMI, Phoenix and
//!   SeaBIOS.
//!
//! # References
//! - IBM PC/AT Technical Reference, BIOS listing (KB_INT, K16)
//! - IBM Personal System/2 and Personal Computer BIOS Interface Technical
//!   Reference, "Keyboard Services" and "Keyboard Scan Codes" tables
//! - Ralf Brown's Interrupt List: INT 09h, INT 16h, BIOS Data Area
//!   (MEMORY.LST 0040h:0017h, 0018h, 0019h, 0071h, 0096h, 0097h)
//! - SeaBIOS `src/kbd.c` (behaviour reference for the F0h/E0h conventions)

/// 0040:0017h - shift flags 1
pub const BDA_FLAGS1: u32 = 0x417;
/// 0040:0018h - shift flags 2
pub const BDA_FLAGS2: u32 = 0x418;
/// 0040:0019h - Alt+keypad character being entered
pub const BDA_ALT_INPUT: u32 = 0x419;
/// 0040:0071h - bit 7 set by Ctrl+Break
pub const BDA_BREAK_FLAG: u32 = 0x471;
/// 0040:0096h - keyboard status 3
pub const BDA_FLAGS3: u32 = 0x496;
/// 0040:0097h - keyboard LED state
pub const BDA_LEDS: u32 = 0x497;

/// Bits of shift flags 1 (0040:0017h)
pub mod flags1 {
    pub const RSHIFT: u8 = 0x01;
    pub const LSHIFT: u8 = 0x02;
    pub const CTRL: u8 = 0x04;
    pub const ALT: u8 = 0x08;
    pub const SCROLL: u8 = 0x10;
    pub const NUM: u8 = 0x20;
    pub const CAPS: u8 = 0x40;
    pub const INSERT: u8 = 0x80;
}

/// Bits of shift flags 2 (0040:0018h)
pub mod flags2 {
    pub const LCTRL: u8 = 0x01;
    pub const LALT: u8 = 0x02;
    pub const SYSREQ: u8 = 0x04;
    /// INT 09h waits for another key
    pub const PAUSE: u8 = 0x08;
    pub const SCROLL_HELD: u8 = 0x10;
    pub const NUM_HELD: u8 = 0x20;
    pub const CAPS_HELD: u8 = 0x40;
    pub const INSERT_HELD: u8 = 0x80;
}

/// Bits of keyboard status 3 (0040:0096h)
pub mod flags3 {
    pub const LAST_E1: u8 = 0x01;
    pub const LAST_E0: u8 = 0x02;
    pub const RCTRL: u8 = 0x04;
    pub const RALT: u8 = 0x08;
    /// 101/102-key enhanced keyboard installed
    pub const KBD_101: u8 = 0x10;
}

/// Bits of the LED state (0040:0097h)
pub mod leds {
    pub const SCROLL: u8 = 0x01;
    pub const NUM: u8 = 0x02;
    pub const CAPS: u8 = 0x04;
}

/// The keyboard state the BIOS keeps in the BIOS Data Area
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KbState {
    pub flags1: u8,
    pub flags2: u8,
    pub flags3: u8,
    pub alt_input: u8,
    pub leds: u8,
}

/// What INT 09h has to do after processing a byte
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KbAction {
    /// Nothing to store
    None,
    /// Store this keystroke in the type-ahead buffer
    Store(u16),
    /// Ctrl+Break: flush the buffer, store 0000h, set 0040:0071h bit 7, INT 1Bh
    CtrlBreak,
    /// Print Screen: INT 05h
    PrintScreen,
    /// Ctrl+Alt+Del
    Reboot,
    /// Pause key (enhanced keyboard E1 sequence, or Ctrl+Num Lock): wait until
    /// the flag [`flags2::PAUSE`] is clear
    Pause,
    /// SysReq pressed or released: INT 15h AH=85h
    SysReq(bool),
}

/// Table entry for keys that produce nothing in a shift state
const NO: u16 = 0;

/// Keystrokes for set 1 make codes 00h-58h: normal, Shift, Ctrl, Alt.
/// Modifier and lock keys are handled separately and have empty entries.
#[rustfmt::skip]
const KEYS: [[u16; 4]; 0x59] = [
    [NO, NO, NO, NO],                         // 00
    [0x011B, 0x011B, 0x011B, 0x01F0],         // 01 Esc
    [0x0231, 0x0221, NO, 0x7800],             // 02 1 !
    [0x0332, 0x0340, 0x0300, 0x7900],         // 03 2 @
    [0x0433, 0x0423, NO, 0x7A00],             // 04 3 #
    [0x0534, 0x0524, NO, 0x7B00],             // 05 4 $
    [0x0635, 0x0625, NO, 0x7C00],             // 06 5 %
    [0x0736, 0x075E, 0x071E, 0x7D00],         // 07 6 ^
    [0x0837, 0x0826, NO, 0x7E00],             // 08 7 &
    [0x0938, 0x092A, NO, 0x7F00],             // 09 8 *
    [0x0A39, 0x0A28, NO, 0x8000],             // 0A 9 (
    [0x0B30, 0x0B29, NO, 0x8100],             // 0B 0 )
    [0x0C2D, 0x0C5F, 0x0C1F, 0x8200],         // 0C - _
    [0x0D3D, 0x0D2B, NO, 0x8300],             // 0D = +
    [0x0E08, 0x0E08, 0x0E7F, 0x0EF0],         // 0E Backspace
    [0x0F09, 0x0F00, 0x94F0, 0xA5F0],         // 0F Tab
    [0x1071, 0x1051, 0x1011, 0x1000],         // 10 Q
    [0x1177, 0x1157, 0x1117, 0x1100],         // 11 W
    [0x1265, 0x1245, 0x1205, 0x1200],         // 12 E
    [0x1372, 0x1352, 0x1312, 0x1300],         // 13 R
    [0x1474, 0x1454, 0x1414, 0x1400],         // 14 T
    [0x1579, 0x1559, 0x1519, 0x1500],         // 15 Y
    [0x1675, 0x1655, 0x1615, 0x1600],         // 16 U
    [0x1769, 0x1749, 0x1709, 0x1700],         // 17 I
    [0x186F, 0x184F, 0x180F, 0x1800],         // 18 O
    [0x1970, 0x1950, 0x1910, 0x1900],         // 19 P
    [0x1A5B, 0x1A7B, 0x1A1B, 0x1AF0],         // 1A [ {
    [0x1B5D, 0x1B7D, 0x1B1D, 0x1BF0],         // 1B ] }
    [0x1C0D, 0x1C0D, 0x1C0A, 0x1CF0],         // 1C Enter
    [NO, NO, NO, NO],                         // 1D Ctrl
    [0x1E61, 0x1E41, 0x1E01, 0x1E00],         // 1E A
    [0x1F73, 0x1F53, 0x1F13, 0x1F00],         // 1F S
    [0x2064, 0x2044, 0x2004, 0x2000],         // 20 D
    [0x2166, 0x2146, 0x2106, 0x2100],         // 21 F
    [0x2267, 0x2247, 0x2207, 0x2200],         // 22 G
    [0x2368, 0x2348, 0x2308, 0x2300],         // 23 H
    [0x246A, 0x244A, 0x240A, 0x2400],         // 24 J
    [0x256B, 0x254B, 0x250B, 0x2500],         // 25 K
    [0x266C, 0x264C, 0x260C, 0x2600],         // 26 L
    [0x273B, 0x273A, NO, 0x27F0],             // 27 ; :
    [0x2827, 0x2822, NO, 0x28F0],             // 28 ' "
    [0x2960, 0x297E, NO, 0x29F0],             // 29 ` ~
    [NO, NO, NO, NO],                         // 2A Left Shift
    [0x2B5C, 0x2B7C, 0x2B1C, 0x2BF0],         // 2B \ |
    [0x2C7A, 0x2C5A, 0x2C1A, 0x2C00],         // 2C Z
    [0x2D78, 0x2D58, 0x2D18, 0x2D00],         // 2D X
    [0x2E63, 0x2E43, 0x2E03, 0x2E00],         // 2E C
    [0x2F76, 0x2F56, 0x2F16, 0x2F00],         // 2F V
    [0x3062, 0x3042, 0x3002, 0x3000],         // 30 B
    [0x316E, 0x314E, 0x310E, 0x3100],         // 31 N
    [0x326D, 0x324D, 0x320D, 0x3200],         // 32 M
    [0x332C, 0x333C, NO, 0x33F0],             // 33 , <
    [0x342E, 0x343E, NO, 0x34F0],             // 34 . >
    [0x352F, 0x353F, NO, 0x35F0],             // 35 / ?
    [NO, NO, NO, NO],                         // 36 Right Shift
    [0x372A, 0x372A, 0x96F0, 0x37F0],         // 37 Keypad *
    [NO, NO, NO, NO],                         // 38 Alt
    [0x3920, 0x3920, 0x3920, 0x3920],         // 39 Space
    [NO, NO, NO, NO],                         // 3A Caps Lock
    [0x3B00, 0x5400, 0x5E00, 0x6800],         // 3B F1
    [0x3C00, 0x5500, 0x5F00, 0x6900],         // 3C F2
    [0x3D00, 0x5600, 0x6000, 0x6A00],         // 3D F3
    [0x3E00, 0x5700, 0x6100, 0x6B00],         // 3E F4
    [0x3F00, 0x5800, 0x6200, 0x6C00],         // 3F F5
    [0x4000, 0x5900, 0x6300, 0x6D00],         // 40 F6
    [0x4100, 0x5A00, 0x6400, 0x6E00],         // 41 F7
    [0x4200, 0x5B00, 0x6500, 0x6F00],         // 42 F8
    [0x4300, 0x5C00, 0x6600, 0x7000],         // 43 F9
    [0x4400, 0x5D00, 0x6700, 0x7100],         // 44 F10
    [NO, NO, NO, NO],                         // 45 Num Lock
    [NO, NO, NO, NO],                         // 46 Scroll Lock
    [0x4700, 0x4737, 0x7700, NO],             // 47 Keypad 7 / Home
    [0x4800, 0x4838, 0x8DF0, NO],             // 48 Keypad 8 / Up
    [0x4900, 0x4939, 0x8400, NO],             // 49 Keypad 9 / PgUp
    [0x4A2D, 0x4A2D, 0x8EF0, 0x4AF0],         // 4A Keypad -
    [0x4B00, 0x4B34, 0x7300, NO],             // 4B Keypad 4 / Left
    [0x4CF0, 0x4C35, 0x8FF0, NO],             // 4C Keypad 5
    [0x4D00, 0x4D36, 0x7400, NO],             // 4D Keypad 6 / Right
    [0x4E2B, 0x4E2B, 0x90F0, 0x4EF0],         // 4E Keypad +
    [0x4F00, 0x4F31, 0x7500, NO],             // 4F Keypad 1 / End
    [0x5000, 0x5032, 0x91F0, NO],             // 50 Keypad 2 / Down
    [0x5100, 0x5133, 0x7600, NO],             // 51 Keypad 3 / PgDn
    [0x5200, 0x5230, 0x92F0, NO],             // 52 Keypad 0 / Ins
    [0x5300, 0x532E, 0x93F0, NO],             // 53 Keypad . / Del
    [NO, NO, NO, NO],                         // 54 SysReq (Alt+Print Screen)
    [NO, NO, NO, NO],                         // 55
    [0x565C, 0x567C, NO, NO],                 // 56 102nd key (left of Z)
    [0x85F0, 0x87F0, 0x89F0, 0x8BF0],         // 57 F11
    [0x86F0, 0x88F0, 0x8AF0, 0x8CF0],         // 58 F12
];

/// Keystrokes for E0-prefixed keys: (make code, [normal, Shift, Ctrl, Alt])
#[rustfmt::skip]
const EXTENDED_KEYS: [(u8, [u16; 4]); 12] = [
    (0x1C, [0xE00D, 0xE00D, 0xE00A, 0xA6F0]), // Keypad Enter
    (0x35, [0xE02F, 0xE02F, 0x95F0, 0xA4F0]), // Keypad /
    (0x47, [0x47E0, 0x47E0, 0x77E0, 0x97F0]), // Home
    (0x48, [0x48E0, 0x48E0, 0x8DE0, 0x98F0]), // Up
    (0x49, [0x49E0, 0x49E0, 0x84E0, 0x99F0]), // Page Up
    (0x4B, [0x4BE0, 0x4BE0, 0x73E0, 0x9BF0]), // Left
    (0x4D, [0x4DE0, 0x4DE0, 0x74E0, 0x9DF0]), // Right
    (0x4F, [0x4FE0, 0x4FE0, 0x75E0, 0x9FF0]), // End
    (0x50, [0x50E0, 0x50E0, 0x91E0, 0xA0F0]), // Down
    (0x51, [0x51E0, 0x51E0, 0x76E0, 0xA1F0]), // Page Down
    (0x52, [0x52E0, 0x52E0, 0x92E0, 0xA2F0]), // Insert
    (0x53, [0x53E0, 0x53E0, 0x93E0, 0xA3F0]), // Delete
];

/// Digit typed by a keypad key while Alt is held (Alt+keypad character entry)
fn keypad_digit(code: u8) -> Option<u8> {
    Some(match code {
        0x52 => 0,
        0x4F => 1,
        0x50 => 2,
        0x51 => 3,
        0x4B => 4,
        0x4C => 5,
        0x4D => 6,
        0x47 => 7,
        0x48 => 8,
        0x49 => 9,
        _ => return None,
    })
}

fn is_letter(code: u8) -> bool {
    matches!(code, 0x10..=0x19 | 0x1E..=0x26 | 0x2C..=0x32)
}

/// Keypad keys whose meaning follows Num Lock
fn is_numeric_keypad(code: u8) -> bool {
    matches!(code, 0x47..=0x53) && code != 0x4A && code != 0x4E
}

impl KbState {
    fn shift(&self) -> bool {
        self.flags1 & (flags1::LSHIFT | flags1::RSHIFT) != 0
    }

    fn ctrl(&self) -> bool {
        self.flags1 & flags1::CTRL != 0
    }

    fn alt(&self) -> bool {
        self.flags1 & flags1::ALT != 0
    }

    fn update_ctrl_alt(&mut self) {
        let ctrl = self.flags2 & flags2::LCTRL != 0 || self.flags3 & flags3::RCTRL != 0;
        let alt = self.flags2 & flags2::LALT != 0 || self.flags3 & flags3::RALT != 0;
        self.flags1 &= !(flags1::CTRL | flags1::ALT);
        if ctrl {
            self.flags1 |= flags1::CTRL;
        }
        if alt {
            self.flags1 |= flags1::ALT;
        }
    }

    /// Left (flags 2) / right (flags 3) Ctrl or Alt. A release of a side that
    /// is not down releases the other side: keyboard drivers such as FreeDOS
    /// KEYB swallow the E0 prefix of a Right Alt release, so the BIOS sees a
    /// plain Alt release (older BIOSes kept a single Alt flag).
    fn modifier(&mut self, extended: bool, make: bool, left: u8, right: u8) {
        let left_down = self.flags2 & left != 0;
        let right_down = self.flags3 & right != 0;
        match (extended, make) {
            (false, true) => self.flags2 |= left,
            (true, true) => self.flags3 |= right,
            (false, false) => {
                self.flags2 &= !left;
                if !left_down {
                    self.flags3 &= !right;
                }
            }
            (true, false) => {
                self.flags3 &= !right;
                if !right_down {
                    self.flags2 &= !left;
                }
            }
        }
        self.update_ctrl_alt();
    }

    fn update_leds(&mut self) {
        let mut l = self.leds & !(leds::SCROLL | leds::NUM | leds::CAPS);
        if self.flags1 & flags1::SCROLL != 0 {
            l |= leds::SCROLL;
        }
        if self.flags1 & flags1::NUM != 0 {
            l |= leds::NUM;
        }
        if self.flags1 & flags1::CAPS != 0 {
            l |= leds::CAPS;
        }
        self.leds = l;
    }

    /// Lock key: toggle on the first make, ignore typematic repeats
    fn lock_key(&mut self, make: bool, active: u8, held: u8) {
        if make {
            if self.flags2 & held == 0 {
                self.flags1 ^= active;
                self.flags2 |= held;
                self.update_leds();
            }
        } else {
            self.flags2 &= !held;
        }
    }

    /// Pause, unless it is held already
    fn pause(&mut self) -> KbAction {
        if self.flags2 & flags2::PAUSE != 0 {
            return KbAction::None;
        }
        self.flags2 |= flags2::PAUSE;
        KbAction::Pause
    }

    /// Process one byte read from port 60h, as INT 09h does
    pub fn process(&mut self, byte: u8) -> KbAction {
        match byte {
            // Overrun, keyboard acknowledge and resend
            0x00 | 0xFF | 0xFA | 0xFE => return KbAction::None,
            0xE0 => {
                self.flags3 |= flags3::LAST_E0;
                return KbAction::None;
            }
            0xE1 => {
                self.flags3 |= flags3::LAST_E1;
                return KbAction::None;
            }
            _ => {}
        }
        let extended = self.flags3 & flags3::LAST_E0 != 0;
        self.flags3 &= !flags3::LAST_E0;
        let make = byte & 0x80 == 0;
        let code = byte & 0x7F;

        // Pause: E1 1D 45 E1 9D C5
        if self.flags3 & flags3::LAST_E1 != 0 {
            if code == 0x1D {
                return KbAction::None;
            }
            self.flags3 &= !flags3::LAST_E1;
            return if byte == 0x45 {
                self.pause()
            } else {
                KbAction::None
            };
        }

        match code {
            0x2A | 0x36 if extended => return KbAction::None, // fake shifts
            0x2A | 0x36 => {
                let bit = if code == 0x2A {
                    flags1::LSHIFT
                } else {
                    flags1::RSHIFT
                };
                if make {
                    self.flags1 |= bit;
                } else {
                    self.flags1 &= !bit;
                }
                return KbAction::None;
            }
            0x1D => {
                self.modifier(extended, make, flags2::LCTRL, flags3::RCTRL);
                return KbAction::None;
            }
            0x38 => {
                if make && !self.alt() {
                    self.alt_input = 0;
                }
                self.modifier(extended, make, flags2::LALT, flags3::RALT);
                if !make && !self.alt() && self.alt_input != 0 {
                    let ch = self.alt_input;
                    self.alt_input = 0;
                    return KbAction::Store(ch as u16);
                }
                return KbAction::None;
            }
            0x3A => {
                self.lock_key(make, flags1::CAPS, flags2::CAPS_HELD);
                return KbAction::None;
            }
            0x45 if !extended => {
                if self.ctrl() {
                    return if make { self.pause() } else { KbAction::None };
                }
                self.lock_key(make, flags1::NUM, flags2::NUM_HELD);
                return KbAction::None;
            }
            0x46 => {
                // E0 46 is Ctrl+Break on the enhanced keyboard, Ctrl+Scroll
                // Lock is Ctrl+Break on the XT/AT keyboard
                if extended || self.ctrl() {
                    return if make {
                        self.flags2 &= !flags2::PAUSE;
                        KbAction::CtrlBreak
                    } else {
                        KbAction::None
                    };
                }
                self.lock_key(make, flags1::SCROLL, flags2::SCROLL_HELD);
                return KbAction::None;
            }
            0x52 if !make => {
                self.flags2 &= !flags2::INSERT_HELD;
                return KbAction::None;
            }
            0x54 => {
                // Once for each press
                let held = self.flags2 & flags2::SYSREQ != 0;
                if make {
                    self.flags2 |= flags2::SYSREQ;
                } else {
                    self.flags2 &= !flags2::SYSREQ;
                }
                return if make == held {
                    KbAction::None
                } else {
                    KbAction::SysReq(make)
                };
            }
            _ => {}
        }

        if !make {
            return KbAction::None;
        }

        if code == 0x53 && self.ctrl() && self.alt() {
            return KbAction::Reboot;
        }

        // The key that ends a pause does nothing else
        if self.flags2 & flags2::PAUSE != 0 {
            self.flags2 &= !flags2::PAUSE;
            return KbAction::None;
        }

        if extended {
            match code {
                0x37 => {
                    // Print Screen (Ctrl+Print Screen is a keystroke)
                    return if self.ctrl() {
                        KbAction::Store(0x7200)
                    } else {
                        KbAction::PrintScreen
                    };
                }
                // Windows and Menu keys: no BIOS keystroke
                0x5B..=0x5D => return KbAction::None,
                _ => {}
            }
            let Some(&(_, entry)) = EXTENDED_KEYS.iter().find(|(c, _)| *c == code) else {
                return KbAction::None;
            };
            let column = if self.alt() {
                3
            } else if self.ctrl() {
                2
            } else if self.shift() {
                1
            } else {
                0
            };
            let key = entry[column];
            if key == 0x52E0 {
                self.toggle_insert();
            }
            return if key == NO {
                KbAction::None
            } else {
                KbAction::Store(key)
            };
        }

        // Alt+keypad digits build a character code, stored when Alt is released
        if self.alt() && !self.ctrl() {
            if let Some(d) = keypad_digit(code) {
                self.alt_input = self.alt_input.wrapping_mul(10).wrapping_add(d);
                return KbAction::None;
            }
        }

        let Some(entry) = KEYS.get(code as usize) else {
            return KbAction::None;
        };
        let key = if self.alt() {
            entry[3]
        } else if self.ctrl() {
            entry[2]
        } else {
            let mut shifted = self.shift();
            if is_letter(code) && self.flags1 & flags1::CAPS != 0 {
                shifted = !shifted;
            }
            if is_numeric_keypad(code) && self.flags1 & flags1::NUM != 0 {
                shifted = !shifted;
            }
            entry[shifted as usize]
        };
        if key == 0x5200 {
            self.toggle_insert();
        }
        if key == NO {
            KbAction::None
        } else {
            KbAction::Store(key)
        }
    }

    fn toggle_insert(&mut self) {
        if self.flags2 & flags2::INSERT_HELD == 0 {
            self.flags1 ^= flags1::INSERT;
            self.flags2 |= flags2::INSERT_HELD;
        }
    }
}

/// How INT 16h hands out a buffered keystroke
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeystrokeView {
    /// Return this keystroke
    Return(u16),
    /// Not visible to this function: remove it from the buffer and look on
    Discard,
}

/// Translate a buffered keystroke for INT 16h. `enhanced` is true for
/// functions 10h/11h, false for the XT-compatible functions 00h/01h.
pub fn int16h_view(key: u16, enhanced: bool) -> KeystrokeView {
    let scan = (key >> 8) as u8;
    let ascii = key as u8;
    if enhanced {
        if ascii == 0xF0 && scan != 0 {
            return KeystrokeView::Return(key & 0xFF00);
        }
        return KeystrokeView::Return(key);
    }
    if scan == 0xE0 {
        // Keypad Enter and keypad / become their main keyboard forms
        let main_scan = if ascii == b'/' { 0x35 } else { 0x1C };
        return KeystrokeView::Return((main_scan as u16) << 8 | ascii as u16);
    }
    if scan > 0x84 || (ascii == 0xF0 && scan != 0) {
        return KeystrokeView::Discard;
    }
    if ascii == 0xE0 && scan != 0 {
        return KeystrokeView::Return(key & 0xFF00);
    }
    KeystrokeView::Return(key)
}

/// Shift flags 2 as INT 16h AH=12h reports them in AH
pub fn extended_shift_flags(st: &KbState) -> u8 {
    let mut ah = st.flags2 & (flags2::LCTRL | flags2::LALT);
    if st.flags3 & flags3::RCTRL != 0 {
        ah |= 0x04;
    }
    if st.flags3 & flags3::RALT != 0 {
        ah |= 0x08;
    }
    ah |= st.flags2 & (flags2::SCROLL_HELD | flags2::NUM_HELD | flags2::CAPS_HELD);
    if st.flags2 & flags2::SYSREQ != 0 {
        ah |= 0x80;
    }
    ah
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(st: &mut KbState, bytes: &[u8]) -> Vec<KbAction> {
        bytes
            .iter()
            .map(|&b| st.process(b))
            .filter(|a| *a != KbAction::None)
            .collect()
    }

    #[test]
    fn letters_shift_and_caps_lock() {
        let mut st = KbState::default();
        assert_eq!(feed(&mut st, &[0x1E, 0x9E]), [KbAction::Store(0x1E61)]);
        assert_eq!(
            feed(&mut st, &[0x2A, 0x1E, 0x9E, 0xAA]),
            [KbAction::Store(0x1E41)]
        );
        // 0xAA is the Left Shift break code, not a keyboard self-test reply
        assert_eq!(st.flags1 & flags1::LSHIFT, 0);
        feed(&mut st, &[0x3A, 0xBA]);
        assert_eq!(st.flags1 & flags1::CAPS, flags1::CAPS);
        assert_eq!(st.leds & leds::CAPS, leds::CAPS);
        assert_eq!(feed(&mut st, &[0x1E]), [KbAction::Store(0x1E41)]);
        // Caps Lock does not affect digits; Shift inverts letters again
        assert_eq!(feed(&mut st, &[0x02]), [KbAction::Store(0x0231)]);
        assert_eq!(
            feed(&mut st, &[0x36, 0x1E, 0xB6]),
            [KbAction::Store(0x1E61)]
        );
    }

    #[test]
    fn lock_keys_ignore_typematic_repeat() {
        let mut st = KbState::default();
        feed(&mut st, &[0x45, 0x45, 0x45]);
        assert_eq!(st.flags1 & flags1::NUM, flags1::NUM);
        feed(&mut st, &[0xC5, 0x45, 0xC5]);
        assert_eq!(st.flags1 & flags1::NUM, 0);
    }

    #[test]
    fn ctrl_and_alt_combinations() {
        let mut st = KbState::default();
        assert_eq!(
            feed(&mut st, &[0x1D, 0x2E, 0x9D]),
            [KbAction::Store(0x2E03)]
        );
        assert_eq!(
            feed(&mut st, &[0x38, 0x2D, 0xB8]),
            [KbAction::Store(0x2D00)]
        );
        assert_eq!(
            feed(&mut st, &[0x38, 0x02, 0xB8]),
            [KbAction::Store(0x7800)]
        );
        // Right Ctrl / Right Alt (E0-prefixed) count as Ctrl / Alt
        assert_eq!(
            feed(&mut st, &[0xE0, 0x1D, 0x1F, 0xE0, 0x9D]),
            [KbAction::Store(0x1F13)]
        );
        assert_eq!(st.flags1 & flags1::CTRL, 0);
        feed(&mut st, &[0xE0, 0x38]);
        assert_eq!(st.flags1 & flags1::ALT, flags1::ALT);
        assert_eq!(st.flags3 & flags3::RALT, flags3::RALT);
        assert_eq!(st.flags2 & flags2::LALT, 0);
        feed(&mut st, &[0xE0, 0xB8]);
        assert_eq!(st.flags1 & flags1::ALT, 0);
        // Right Alt released without its E0 prefix (swallowed by KEYB)
        feed(&mut st, &[0xE0, 0x38, 0xB8]);
        assert_eq!(st.flags1 & flags1::ALT, 0);
        assert_eq!(st.flags3 & flags3::RALT, 0);
        // Both Alts down: releasing one keeps Alt active
        feed(&mut st, &[0x38, 0xE0, 0x38, 0xB8]);
        assert_eq!(st.flags1 & flags1::ALT, flags1::ALT);
        feed(&mut st, &[0xE0, 0xB8]);
        assert_eq!(st.flags1 & flags1::ALT, 0);
    }

    #[test]
    fn alt_keypad_enters_character_codes() {
        let mut st = KbState::default();
        // Alt + 1 3 4 on the keypad = 134 (a ring in code page 437/850)
        assert_eq!(
            feed(&mut st, &[0x38, 0x4F, 0xCF, 0x51, 0xD1, 0x4B, 0xCB, 0xB8]),
            [KbAction::Store(0x0086)]
        );
        assert_eq!(st.alt_input, 0);
    }

    #[test]
    fn keypad_follows_num_lock() {
        let mut st = KbState::default();
        assert_eq!(feed(&mut st, &[0x48]), [KbAction::Store(0x4800)]);
        feed(&mut st, &[0x45, 0xC5]);
        assert_eq!(feed(&mut st, &[0x48]), [KbAction::Store(0x4838)]);
        // Shift with Num Lock gives the cursor key
        assert_eq!(
            feed(&mut st, &[0x2A, 0x48, 0xAA]),
            [KbAction::Store(0x4800)]
        );
    }

    #[test]
    fn extended_keys_and_fake_shifts() {
        let mut st = KbState::default();
        // Grey Up with Num Lock on: E0 2A E0 48
        feed(&mut st, &[0x45, 0xC5]);
        assert_eq!(
            feed(&mut st, &[0xE0, 0x2A, 0xE0, 0x48, 0xE0, 0xC8, 0xE0, 0xAA]),
            [KbAction::Store(0x48E0)]
        );
        assert_eq!(st.flags1 & (flags1::LSHIFT | flags1::RSHIFT), 0);
        assert_eq!(feed(&mut st, &[0xE0, 0x1C]), [KbAction::Store(0xE00D)]);
        assert_eq!(feed(&mut st, &[0xE0, 0x35]), [KbAction::Store(0xE02F)]);
        assert_eq!(feed(&mut st, &[0x57]), [KbAction::Store(0x85F0)]);
        assert_eq!(feed(&mut st, &[0x56]), [KbAction::Store(0x565C)]);
        assert!(feed(&mut st, &[0xE0, 0x5B, 0xE0, 0xDB]).is_empty());
    }

    #[test]
    fn insert_toggles_once_per_press() {
        let mut st = KbState::default();
        assert_eq!(
            feed(&mut st, &[0xE0, 0x52, 0xE0, 0x52]),
            [KbAction::Store(0x52E0), KbAction::Store(0x52E0)]
        );
        assert_eq!(st.flags1 & flags1::INSERT, flags1::INSERT);
        feed(&mut st, &[0xE0, 0xD2, 0x52, 0xD2]);
        assert_eq!(st.flags1 & flags1::INSERT, 0);
    }

    #[test]
    fn special_keys() {
        let mut st = KbState::default();
        assert_eq!(
            feed(&mut st, &[0x1D, 0xE0, 0x46, 0xE0, 0xC6, 0x9D]),
            [KbAction::CtrlBreak]
        );
        assert_eq!(
            feed(&mut st, &[0xE1, 0x1D, 0x45, 0xE1, 0x9D, 0xC5]),
            [KbAction::Pause]
        );
        assert_eq!(st.flags1 & flags1::NUM, 0, "Pause must not toggle Num Lock");
        // Shift and the release of a key do not end the pause, and Pause again
        // does not start a second one
        assert_eq!(st.flags2 & flags2::PAUSE, flags2::PAUSE);
        let keys = [0x2A, 0xAA, 0x9E, 0xE1, 0x1D, 0x45, 0xE1, 0x9D, 0xC5];
        assert!(feed(&mut st, &keys).is_empty());
        assert_eq!(st.flags2 & flags2::PAUSE, flags2::PAUSE);
        assert_eq!(
            feed(&mut st, &[0x1E, 0x9E, 0x1E]),
            [KbAction::Store(0x1E61)]
        );
        assert_eq!(st.flags2 & flags2::PAUSE, 0);
        assert_eq!(
            feed(&mut st, &[0x54, 0x54, 0xD4]),
            [KbAction::SysReq(true), KbAction::SysReq(false)]
        );
        assert_eq!(
            feed(&mut st, &[0xE0, 0x2A, 0xE0, 0x37]),
            [KbAction::PrintScreen]
        );
        assert_eq!(feed(&mut st, &[0x1D, 0x38, 0xE0, 0x53]), [KbAction::Reboot]);
    }

    #[test]
    fn int16h_views() {
        use KeystrokeView::*;
        assert_eq!(int16h_view(0x1E61, false), Return(0x1E61));
        assert_eq!(int16h_view(0x48E0, false), Return(0x4800));
        assert_eq!(int16h_view(0x48E0, true), Return(0x48E0));
        assert_eq!(int16h_view(0xE00D, false), Return(0x1C0D));
        assert_eq!(int16h_view(0xE02F, false), Return(0x352F));
        assert_eq!(int16h_view(0xE00D, true), Return(0xE00D));
        assert_eq!(int16h_view(0x85F0, false), Discard);
        assert_eq!(int16h_view(0x85F0, true), Return(0x8500));
        assert_eq!(int16h_view(0x01F0, false), Discard);
        assert_eq!(int16h_view(0x8DE0, false), Discard);
        // Characters stored by KEYB or Alt+keypad have scan code 0
        assert_eq!(int16h_view(0x00F0, false), Return(0x00F0));
        assert_eq!(int16h_view(0x0086, false), Return(0x0086));
        assert_eq!(int16h_view(0x0000, false), Return(0x0000));
    }
}
