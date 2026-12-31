//! PC keyboard input from the host
//!
//! Host keys are physical key positions (SDL2 / USB HID scan codes). They
//! become scan code set 1 bytes, exactly what an MF-II keyboard behind an
//! 8042 with translation enabled delivers, including the E0/E1 prefixes.
//! The emulated machine's BIOS and keyboard drivers (KEYB for national
//! layouts, Windows' keyboard driver, ...) turn these into characters, so
//! the guest's own layout setting decides what a key types, as on real
//! hardware.
//!
//! # References
//! - IBM PS/2 Hardware Interface Technical Reference, "Keyboard" (scan code
//!   set 1 tables)
//! - USB HID Usage Tables, Keyboard/Keypad page (07h), which SDL2 scan codes
//!   follow: <https://wiki.libsdl.org/SDL2/SDL_Scancode>
//! - Microsoft, "Keyboard Scan Code Specification" (USB usage to set 1 table)

use std::collections::VecDeque;

/// A physical PC key as the keyboard reports it
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum PcKey {
    /// Key with a one-byte set 1 make code
    Set1(u8),
    /// Key with an E0-prefixed set 1 make code
    Extended(u8),
    /// The Pause/Break key (E1 sequence, no break code)
    Pause,
}

impl PcKey {
    /// Key for the emulator's legacy one-byte key codes, where 5Dh and 5Eh
    /// stand for Right Ctrl and Right Alt
    pub fn from_legacy(code: u8) -> Self {
        match code {
            SCANCODE_RIGHT_CTRL => PcKey::Extended(0x1D),
            SCANCODE_RIGHT_ALT => PcKey::Extended(0x38),
            c => PcKey::Set1(c & 0x7F),
        }
    }
}

/// The keyboard's view of which host keys are down. Turns key presses and
/// releases into set 1 byte sequences.
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct HostKeyboard {
    /// Keys down: (key as pressed by the host, key as sent to the PC)
    held: Vec<(PcKey, PcKey)>,
}

impl HostKeyboard {
    pub fn new() -> Self {
        Self::default()
    }

    fn is_held(&self, sent: PcKey) -> bool {
        self.held.iter().any(|&(_, s)| s == sent)
    }

    fn ctrl_held(&self) -> bool {
        self.is_held(PcKey::Set1(0x1D)) || self.is_held(PcKey::Extended(0x1D))
    }

    fn alt_held(&self) -> bool {
        self.is_held(PcKey::Set1(0x38)) || self.is_held(PcKey::Extended(0x38))
    }

    fn make_bytes(key: PcKey) -> Vec<u8> {
        match key {
            PcKey::Set1(c) => vec![c],
            PcKey::Extended(c) => vec![0xE0, c],
            PcKey::Pause => vec![0xE1, 0x1D, 0x45, 0xE1, 0x9D, 0xC5],
        }
    }

    fn break_bytes(key: PcKey) -> Vec<u8> {
        match key {
            PcKey::Set1(c) => vec![c | 0x80],
            PcKey::Extended(c) => vec![0xE0, c | 0x80],
            PcKey::Pause => vec![],
        }
    }

    /// Bytes the keyboard sends when `key` goes down. Pressing a key that is
    /// already down repeats its make code, like typematic repeat.
    pub fn press(&mut self, key: PcKey) -> Vec<u8> {
        if let Some(&(_, sent)) = self.held.iter().find(|&&(k, _)| k == key) {
            return Self::make_bytes(sent);
        }
        let sent = match key {
            // Ctrl+Pause is Break, Alt+Print Screen is SysReq
            PcKey::Pause if self.ctrl_held() => PcKey::Extended(0x46),
            PcKey::Extended(0x37) if self.alt_held() => PcKey::Set1(0x54),
            k => k,
        };
        if sent == PcKey::Pause {
            return Self::make_bytes(sent);
        }
        self.held.push((key, sent));
        Self::make_bytes(sent)
    }

    /// Bytes the keyboard sends when `key` goes up (nothing if it was not down)
    pub fn release(&mut self, key: PcKey) -> Vec<u8> {
        match self.held.iter().position(|&(k, _)| k == key) {
            Some(i) => Self::break_bytes(self.held.remove(i).1),
            None => Vec::new(),
        }
    }

    /// Send Ctrl+Alt+Delete to the guest, independently of the host OS.
    /// Keep any modifiers or Delete that are already held by the host.
    pub fn ctrl_alt_delete(&mut self) -> Vec<u8> {
        let ctrl = PcKey::Set1(0x1D);
        let alt = PcKey::Set1(0x38);
        let delete = PcKey::Extended(0x53);
        let add_ctrl = !self.ctrl_held();
        let add_alt = !self.alt_held();
        let add_delete = !self.is_held(delete);
        let mut bytes = Vec::new();
        if add_ctrl {
            bytes.extend(self.press(ctrl));
        }
        if add_alt {
            bytes.extend(self.press(alt));
        }
        bytes.extend(self.press(delete));
        if add_delete {
            bytes.extend(self.release(delete));
        }
        if add_alt {
            bytes.extend(self.release(alt));
        }
        if add_ctrl {
            bytes.extend(self.release(ctrl));
        }
        bytes
    }

    /// Release the keys that are down here and not in `other`
    pub fn release_but(&mut self, other: &HostKeyboard) -> Vec<u8> {
        let mut bytes = Vec::new();
        self.held.retain(|&(key, sent)| {
            let stays = other.held.iter().any(|&(k, _)| k == key);
            if !stays {
                bytes.extend(Self::break_bytes(sent));
            }
            stays
        });
        bytes
    }

    /// Release every key that is down (for example when the window loses
    /// focus and the host will not report the releases)
    pub fn release_all(&mut self) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (_, sent) in std::mem::take(&mut self.held) {
            bytes.extend(Self::break_bytes(sent));
        }
        bytes
    }
}

/// Scan code bytes waiting for the BIOS while no keyboard interrupt can be
/// delivered (before boot, or when the program runs without a BIOS)
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Keyboard {
    bytes: VecDeque<u8>,
}

/// Bytes kept while nobody reads them; more are dropped like a keyboard
/// whose buffer overflowed
const KEYBOARD_QUEUE_SIZE: usize = 64;

impl Keyboard {
    pub fn new() -> Self {
        Self {
            bytes: VecDeque::new(),
        }
    }

    /// Queue a scan code byte
    pub fn push(&mut self, byte: u8) {
        if self.bytes.len() < KEYBOARD_QUEUE_SIZE {
            self.bytes.push_back(byte);
        }
    }

    /// Queue the make code of a one-byte key code (see [`PcKey::from_legacy`])
    pub fn key_press(&mut self, code: u8) {
        for b in HostKeyboard::make_bytes(PcKey::from_legacy(code)) {
            self.push(b);
        }
    }

    /// Queue the break code of a one-byte key code
    pub fn key_release(&mut self, code: u8) {
        for b in HostKeyboard::break_bytes(PcKey::from_legacy(code)) {
            self.push(b);
        }
    }

    /// Check if there are bytes waiting
    pub fn has_data(&self) -> bool {
        !self.bytes.is_empty()
    }

    /// Take the next byte
    pub fn pop(&mut self) -> Option<u8> {
        self.bytes.pop_front()
    }

    /// Clear the queue
    pub fn clear(&mut self) {
        self.bytes.clear();
    }

    /// Whether the key with this scan code was pressed, for the POST screen
    pub fn has(&self, scancode: u8) -> bool {
        self.bytes.contains(&scancode)
    }
}

impl Default for Keyboard {
    fn default() -> Self {
        Self::new()
    }
}

// PC keyboard scan codes (Set 1) for common keys
pub const SCANCODE_ESC: u8 = 0x01;
pub const SCANCODE_1: u8 = 0x02;
pub const SCANCODE_2: u8 = 0x03;
pub const SCANCODE_3: u8 = 0x04;
pub const SCANCODE_4: u8 = 0x05;
pub const SCANCODE_5: u8 = 0x06;
pub const SCANCODE_6: u8 = 0x07;
pub const SCANCODE_7: u8 = 0x08;
pub const SCANCODE_8: u8 = 0x09;
pub const SCANCODE_9: u8 = 0x0A;
pub const SCANCODE_0: u8 = 0x0B;
pub const SCANCODE_MINUS: u8 = 0x0C;
pub const SCANCODE_EQUALS: u8 = 0x0D;
pub const SCANCODE_BACKSPACE: u8 = 0x0E;
pub const SCANCODE_TAB: u8 = 0x0F;
pub const SCANCODE_Q: u8 = 0x10;
pub const SCANCODE_W: u8 = 0x11;
pub const SCANCODE_E: u8 = 0x12;
pub const SCANCODE_R: u8 = 0x13;
pub const SCANCODE_T: u8 = 0x14;
pub const SCANCODE_Y: u8 = 0x15;
pub const SCANCODE_U: u8 = 0x16;
pub const SCANCODE_I: u8 = 0x17;
pub const SCANCODE_O: u8 = 0x18;
pub const SCANCODE_P: u8 = 0x19;
pub const SCANCODE_LEFT_BRACKET: u8 = 0x1A;
pub const SCANCODE_RIGHT_BRACKET: u8 = 0x1B;
pub const SCANCODE_ENTER: u8 = 0x1C;
pub const SCANCODE_LEFT_CTRL: u8 = 0x1D;
pub const SCANCODE_A: u8 = 0x1E;
pub const SCANCODE_S: u8 = 0x1F;
pub const SCANCODE_D: u8 = 0x20;
pub const SCANCODE_F: u8 = 0x21;
pub const SCANCODE_G: u8 = 0x22;
pub const SCANCODE_H: u8 = 0x23;
pub const SCANCODE_J: u8 = 0x24;
pub const SCANCODE_K: u8 = 0x25;
pub const SCANCODE_L: u8 = 0x26;
pub const SCANCODE_SEMICOLON: u8 = 0x27;
pub const SCANCODE_APOSTROPHE: u8 = 0x28;
pub const SCANCODE_BACKTICK: u8 = 0x29;
pub const SCANCODE_LEFT_SHIFT: u8 = 0x2A;
pub const SCANCODE_BACKSLASH: u8 = 0x2B;
pub const SCANCODE_Z: u8 = 0x2C;
pub const SCANCODE_X: u8 = 0x2D;
pub const SCANCODE_C: u8 = 0x2E;
pub const SCANCODE_V: u8 = 0x2F;
pub const SCANCODE_B: u8 = 0x30;
pub const SCANCODE_N: u8 = 0x31;
pub const SCANCODE_M: u8 = 0x32;
pub const SCANCODE_COMMA: u8 = 0x33;
pub const SCANCODE_PERIOD: u8 = 0x34;
pub const SCANCODE_SLASH: u8 = 0x35;
pub const SCANCODE_RIGHT_SHIFT: u8 = 0x36;
pub const SCANCODE_KP_STAR: u8 = 0x37;
pub const SCANCODE_LEFT_ALT: u8 = 0x38;
pub const SCANCODE_SPACE: u8 = 0x39;
pub const SCANCODE_CAPS_LOCK: u8 = 0x3A;
pub const SCANCODE_F1: u8 = 0x3B;
pub const SCANCODE_F2: u8 = 0x3C;
pub const SCANCODE_F3: u8 = 0x3D;
pub const SCANCODE_F4: u8 = 0x3E;
pub const SCANCODE_F5: u8 = 0x3F;
pub const SCANCODE_F6: u8 = 0x40;
pub const SCANCODE_F7: u8 = 0x41;
pub const SCANCODE_F8: u8 = 0x42;
pub const SCANCODE_F9: u8 = 0x43;
pub const SCANCODE_F10: u8 = 0x44;
// Extended scancodes (normally E0-prefixed, but we use simplified values)
pub const SCANCODE_RIGHT_CTRL: u8 = 0x5D; // Right Ctrl (extended scancode E0 1D)
pub const SCANCODE_RIGHT_ALT: u8 = 0x5E; // Right Alt/AltGr (extended scancode E0 38)

/// Map an SDL2 scan code (USB HID usage on the keyboard page) to the PC key
/// at the same physical position
pub fn sdl2_scancode_to_key(sdl_scancode: u32) -> Option<PcKey> {
    use PcKey::{Extended as E, Set1 as S};
    Some(match sdl_scancode {
        // Letters A-Z (HID 4-29)
        4 => S(0x1E),
        5 => S(0x30),
        6 => S(0x2E),
        7 => S(0x20),
        8 => S(0x12),
        9 => S(0x21),
        10 => S(0x22),
        11 => S(0x23),
        12 => S(0x17),
        13 => S(0x24),
        14 => S(0x25),
        15 => S(0x26),
        16 => S(0x32),
        17 => S(0x31),
        18 => S(0x18),
        19 => S(0x19),
        20 => S(0x10),
        21 => S(0x13),
        22 => S(0x1F),
        23 => S(0x14),
        24 => S(0x16),
        25 => S(0x2F),
        26 => S(0x11),
        27 => S(0x2D),
        28 => S(0x15),
        29 => S(0x2C),
        // Digits 1-9, 0 (HID 30-39)
        30..=39 => S(0x02 + (sdl_scancode - 30) as u8),
        40 => S(0x1C), // Return
        41 => S(0x01), // Escape
        42 => S(0x0E), // Backspace
        43 => S(0x0F), // Tab
        44 => S(0x39), // Space
        45 => S(0x0C), // - (Swedish +)
        46 => S(0x0D), // = (Swedish acute accent)
        47 => S(0x1A), // [ (Swedish a-ring)
        48 => S(0x1B), // ] (Swedish diaeresis)
        49 => S(0x2B), // Backslash
        50 => S(0x2B), // Non-US # (ISO key left of Enter, Swedish ')
        51 => S(0x27), // ; (Swedish o-diaeresis)
        52 => S(0x28), // ' (Swedish a-diaeresis)
        53 => S(0x29), // ` (Swedish section sign)
        54 => S(0x33), // ,
        55 => S(0x34), // .
        56 => S(0x35), // / (Swedish -)
        57 => S(0x3A), // Caps Lock
        // F1-F10, F11, F12
        58..=67 => S(0x3B + (sdl_scancode - 58) as u8),
        68 => S(0x57),
        69 => S(0x58),
        70 => E(0x37), // Print Screen
        71 => S(0x46), // Scroll Lock
        72 => PcKey::Pause,
        73 => E(0x52),  // Insert
        74 => E(0x47),  // Home
        75 => E(0x49),  // Page Up
        76 => E(0x53),  // Delete
        77 => E(0x4F),  // End
        78 => E(0x51),  // Page Down
        79 => E(0x4D),  // Right
        80 => E(0x4B),  // Left
        81 => E(0x50),  // Down
        82 => E(0x48),  // Up
        83 => S(0x45),  // Num Lock
        84 => E(0x35),  // Keypad /
        85 => S(0x37),  // Keypad *
        86 => S(0x4A),  // Keypad -
        87 => S(0x4E),  // Keypad +
        88 => E(0x1C),  // Keypad Enter
        89 => S(0x4F),  // Keypad 1
        90 => S(0x50),  // Keypad 2
        91 => S(0x51),  // Keypad 3
        92 => S(0x4B),  // Keypad 4
        93 => S(0x4C),  // Keypad 5
        94 => S(0x4D),  // Keypad 6
        95 => S(0x47),  // Keypad 7
        96 => S(0x48),  // Keypad 8
        97 => S(0x49),  // Keypad 9
        98 => S(0x52),  // Keypad 0
        99 => S(0x53),  // Keypad .
        100 => S(0x56), // Non-US backslash (ISO key left of Z, Swedish < >)
        101 => E(0x5D), // Application (Menu)
        103 => S(0x59), // Keypad = (Mac)
        // Japanese and Brazilian keys
        135 => S(0x73), // International1 (Ro, Brazilian / ?)
        136 => S(0x70), // International2 (Katakana/Hiragana)
        137 => S(0x7D), // International3 (Yen)
        138 => S(0x79), // International4 (Henkan)
        139 => S(0x7B), // International5 (Muhenkan)
        133 => S(0x7E), // Keypad , (Brazilian keypad .)
        // Modifiers
        224 => S(0x1D), // Left Ctrl
        225 => S(0x2A), // Left Shift
        226 => S(0x38), // Left Alt
        227 => E(0x5B), // Left GUI (Windows)
        228 => E(0x1D), // Right Ctrl
        229 => S(0x36), // Right Shift
        230 => E(0x38), // Right Alt (AltGr)
        231 => E(0x5C), // Right GUI (Windows)
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_queue_keeps_make_and_break_codes() {
        let mut kb = Keyboard::new();
        assert!(!kb.has_data());
        kb.key_press(SCANCODE_LEFT_SHIFT);
        kb.key_press(SCANCODE_A);
        kb.key_release(SCANCODE_A);
        kb.key_release(SCANCODE_LEFT_SHIFT);
        kb.key_press(SCANCODE_RIGHT_ALT);
        let bytes: Vec<u8> = std::iter::from_fn(|| kb.pop()).collect();
        assert_eq!(bytes, [0x2A, 0x1E, 0x9E, 0xAA, 0xE0, 0x38]);
    }

    #[test]
    fn keyboard_queue_overflow_and_clear() {
        let mut kb = Keyboard::new();
        for _ in 0..100 {
            kb.push(SCANCODE_A);
        }
        let mut count = 0;
        while kb.pop().is_some() {
            count += 1;
        }
        assert_eq!(count, KEYBOARD_QUEUE_SIZE);
        kb.push(SCANCODE_ESC);
        assert!(kb.has(SCANCODE_ESC));
        kb.clear();
        assert!(!kb.has_data());
    }

    #[test]
    fn host_keyboard_sequences() {
        let mut hk = HostKeyboard::new();
        assert_eq!(hk.press(PcKey::Extended(0x48)), [0xE0, 0x48]);
        // Typematic repeat resends the make code
        assert_eq!(hk.press(PcKey::Extended(0x48)), [0xE0, 0x48]);
        assert_eq!(hk.release(PcKey::Extended(0x48)), [0xE0, 0xC8]);
        assert!(hk.release(PcKey::Extended(0x48)).is_empty());
        assert_eq!(hk.press(PcKey::Pause), [0xE1, 0x1D, 0x45, 0xE1, 0x9D, 0xC5]);
        assert!(hk.release(PcKey::Pause).is_empty());
    }

    #[test]
    fn guest_ctrl_alt_delete_has_make_and_break_codes() {
        let mut hk = HostKeyboard::new();
        assert_eq!(
            hk.ctrl_alt_delete(),
            [0x1D, 0x38, 0xE0, 0x53, 0xE0, 0xD3, 0xB8, 0x9D]
        );
        assert!(hk.release_all().is_empty());
    }

    #[test]
    fn guest_ctrl_alt_delete_preserves_held_keys() {
        let mut hk = HostKeyboard::new();
        let ctrl = PcKey::Extended(0x1D);
        let alt = PcKey::Extended(0x38);
        let delete = PcKey::Extended(0x53);
        hk.press(ctrl);
        assert_eq!(hk.ctrl_alt_delete(), [0x38, 0xE0, 0x53, 0xE0, 0xD3, 0xB8]);
        hk.press(alt);
        assert_eq!(hk.ctrl_alt_delete(), [0xE0, 0x53, 0xE0, 0xD3]);
        hk.press(delete);
        assert_eq!(hk.ctrl_alt_delete(), [0xE0, 0x53]);
        assert_eq!(hk.release(delete), [0xE0, 0xD3]);
        assert_eq!(hk.release(alt), [0xE0, 0xB8]);
        assert_eq!(hk.release(ctrl), [0xE0, 0x9D]);
        assert!(hk.release_all().is_empty());
    }

    #[test]
    fn host_keyboard_ctrl_break_and_sysreq() {
        let mut hk = HostKeyboard::new();
        hk.press(PcKey::Set1(0x1D));
        assert_eq!(hk.press(PcKey::Pause), [0xE0, 0x46]);
        assert_eq!(hk.release(PcKey::Pause), [0xE0, 0xC6]);
        hk.release(PcKey::Set1(0x1D));
        hk.press(PcKey::Extended(0x38));
        assert_eq!(hk.press(PcKey::Extended(0x37)), [0x54]);
        // Released as SysReq even if Alt goes up first
        hk.release(PcKey::Extended(0x38));
        assert_eq!(hk.release(PcKey::Extended(0x37)), [0xD4]);
    }

    #[test]
    fn host_keyboard_release_all() {
        let mut hk = HostKeyboard::new();
        hk.press(PcKey::Set1(0x38));
        hk.press(PcKey::Extended(0x1D));
        assert_eq!(hk.release_all(), [0xB8, 0xE0, 0x9D]);
        assert!(hk.release_all().is_empty());
    }

    #[test]
    fn sdl2_iso_keys_map_to_their_positions() {
        // Swedish a-ring, a-diaeresis, o-diaeresis and the < > key
        assert_eq!(sdl2_scancode_to_key(47), Some(PcKey::Set1(0x1A)));
        assert_eq!(sdl2_scancode_to_key(52), Some(PcKey::Set1(0x28)));
        assert_eq!(sdl2_scancode_to_key(51), Some(PcKey::Set1(0x27)));
        assert_eq!(sdl2_scancode_to_key(100), Some(PcKey::Set1(0x56)));
        assert_eq!(sdl2_scancode_to_key(50), Some(PcKey::Set1(0x2B)));
        assert_eq!(sdl2_scancode_to_key(230), Some(PcKey::Extended(0x38)));
        assert_eq!(sdl2_scancode_to_key(82), Some(PcKey::Extended(0x48)));
        assert_eq!(sdl2_scancode_to_key(96), Some(PcKey::Set1(0x48)));
        assert_eq!(sdl2_scancode_to_key(39), Some(PcKey::Set1(0x0B)));
        assert_eq!(sdl2_scancode_to_key(69), Some(PcKey::Set1(0x58)));
    }

    #[test]
    fn sdl2_letters_match_qwerty_positions() {
        let letters = "abcdefghijklmnopqrstuvwxyz";
        let set1 = [
            0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31,
            0x18, 0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C,
        ];
        for (i, _) in letters.chars().enumerate() {
            assert_eq!(
                sdl2_scancode_to_key(4 + i as u32),
                Some(PcKey::Set1(set1[i]))
            );
        }
    }
}
