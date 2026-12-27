//! J-Cart: cartridges by Codemasters with sockets for the pads of players 3 and 4
//!
//! Both pads share a word at $380000-$3FFFFF: the low byte has the lines of player 3
//! and the high one those of player 4. Bit 0 of what a program writes there is the
//! select line of both.
//!
//! # References
//!
//! - Genesis Plus GX, for the lines and the games

use crate::pad::buttons;

/// Product codes of the games: Micro Machines 2, Pete Sampras Tennis and its successor
const CODES: [&[u8; 8]; 3] = [b"T-120096", b"T-120066", b"T-123456"];
/// Games without a product code, by it, the stack pointer at the start, and the checksum
const UNNAMED: [(&[u8; 8], Option<u32>, u16); 5] = [
    (b"00000000", Some(0x444E_4C44), 0x168B), // Micro Machines Military
    (b"00000000", Some(0x444E_4C44), 0x165E), // Micro Machines Turbo Tournament 96
    (b"00000000", Some(0xFFFF_FFFC), 0x168B), // Super Skidmarks
    (b"00000000", Some(0xFFFF_FFFC), 0x165E), // Pete Sampras Tennis, prototype
    (b"XXXXXXXX", None, 0xDF39),              // Pete Sampras Tennis 96, prototype
];

/// The sockets, and the pads in them
#[derive(Debug, Clone, Default)]
pub struct JCart {
    /// Pressed buttons, see [`buttons`]
    pub buttons: [u16; 2],
    /// The select line is low.
    pub is_selected: bool,
}

impl JCart {
    /// Find out whether the game has them.
    pub fn detect(rom: &[u8]) -> Option<Self> {
        let product = rom.get(0x180..0x18E)?;
        let has_code = |code: &[u8]| product.windows(code.len()).any(|part| part == code);
        let stack = u32::from_be_bytes([rom[0], rom[1], rom[2], rom[3]]);
        let checksum = u16::from_be_bytes([rom[0x18E], rom[0x18F]]);
        let is_known = CODES.iter().any(|code| has_code(*code))
            || UNNAMED.iter().any(|&(code, its_stack, its_checksum)| {
                has_code(code)
                    && its_stack.is_none_or(|its| its == stack)
                    && its_checksum == checksum
            });
        is_known.then(Self::default)
    }

    pub fn is_here(addr: u32) -> bool {
        addr >> 19 == 7
    }

    /// Lines of a pad with three buttons. A pressed button is 0.
    fn lines(&self, player: usize) -> u16 {
        use buttons::{A, B, C, DOWN, START, UP};
        let pressed = self.buttons[player];
        let is_free = |button: u16| (pressed & button == 0) as u16;
        if self.is_selected {
            is_free(UP) | is_free(DOWN) << 1 | is_free(A) << 4 | is_free(START) << 5
        } else {
            !pressed & (0x0F | B | C)
        }
    }

    pub fn read(&self) -> u16 {
        let select = !self.is_selected as u16;
        self.lines(1) << 8 | select << 6 | self.lines(0)
    }

    pub fn write(&mut self, val: u8) {
        self.is_selected = val & 1 == 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cartridge::Cartridge;

    fn rom(product: &[u8; 8], stack: u32, checksum: u16) -> Vec<u8> {
        let mut rom = vec![0x11; 0x10_0000];
        rom[..4].copy_from_slice(&stack.to_be_bytes());
        rom[0x183..0x18B].copy_from_slice(product);
        rom[0x18E..0x190].copy_from_slice(&checksum.to_be_bytes());
        rom
    }

    #[test]
    fn games_are_recognized() {
        let is_j_cart = |rom: Vec<u8>| Cartridge::new(&rom).j_cart_mut().is_some();
        assert!(is_j_cart(rom(b"T-120096", 0, 0)));
        assert!(is_j_cart(rom(b"00000000", 0xFFFF_FFFC, 0x165E)));
        assert!(!is_j_cart(rom(b"00000000", 0xFFFF_FFFC, 0x1234)));
        assert!(!is_j_cart(rom(b"00000000", 0x00FF_0000, 0x165E)));
        // This cartridge has the board without the sockets.
        assert!(!is_j_cart(rom(b"T-120106", 0, 0)));
    }

    #[test]
    fn a_program_reads_both_pads() {
        let mut cartridge = Cartridge::new(&rom(b"T-120096", 0, 0));
        let nothing = 0x3FFF;
        assert_eq!(cartridge.read_word(0x38_FFFE), nothing);
        let pads = cartridge.j_cart_mut().unwrap();
        pads.buttons = [buttons::RIGHT | buttons::C, buttons::UP | buttons::START];
        assert_eq!(cartridge.read_word(0x38_FFFE), nothing & !0x0128);
        cartridge.write_word(0x38_FFFE, 0);
        // Up, down, A and start, with the select line low
        assert_eq!(cartridge.read_word(0x38_FFFE), 0x12B3);
        cartridge.write_word(0x38_FFFE, 1);
        assert_eq!(cartridge.read_word(0x38_FFFE), nothing & !0x0128);
    }
}
