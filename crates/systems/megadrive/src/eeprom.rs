//! Serial EEPROMs in cartridges, for saves
//!
//! The program drives the two lines of the chip itself, through latches that differ
//! between the makers of the boards. Hardly any header describes the chip, so the
//! games are known by their product codes.
//!
//! | Board | Clock | Data in | Data out | Address |
//! |-------|-------|---------|----------|---------|
//! | Sega | D1 | D0 | D0 | $200001 |
//! | Electronic Arts | D6 | D7 | D7 | $200001 |
//! | Acclaim, 2 MB | D1 | D0 | D1 | $200000 |
//! | Acclaim, 4 MB | D0 of $200000 | D0 of $200001 | D0 | shares its place with the ROM |
//! | Codemasters | D1 | D0 | D7 of $380001 | $300000 |
//!
//! Some Codemasters cartridges also have sockets for pads, see `j_cart.rs`.
//!
//! # References
//!
//! - Genesis Plus GX, for the boards and the chips of the games

use emu_core::eeprom_24c::{Eeprom24c, Kind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Board {
    Sega,
    ElectronicArts,
    Acclaim2M,
    Acclaim4M,
    Codemasters,
}

/// Games by a part of the product code. One with a space in front also exists
/// changed for save RAM, which the header then declares.
const GAMES: [(&str, Board, Kind); 28] = {
    use Board::*;
    use Kind::*;
    [
        ("T-50176", ElectronicArts, X24c01HighFirst), // Rings of Power
        ("T-50396", ElectronicArts, X24c01HighFirst), // NHLPA Hockey 93
        ("T-50446", ElectronicArts, X24c01HighFirst), // John Madden Football 93
        ("T-50516", ElectronicArts, X24c01HighFirst), // the same, Championship Edition
        ("T-50606", ElectronicArts, X24c01HighFirst), // Bill Walsh College Football
        (" T-12046", Sega, X24c01HighFirst),          // Mega Man: The Wily Wars
        (" T-12053", Sega, X24c01HighFirst),          // Rockman Mega World
        ("MK-1215", Sega, X24c01HighFirst),           // Evander Holyfield's Boxing
        ("MK-1228", Sega, X24c01HighFirst),           // Greatest Heavyweights
        ("G-5538", Sega, X24c01HighFirst),            // the same, Japan
        ("PR-1993", Sega, X24c01HighFirst),           // the same, prototype
        (" G-4060", Sega, X24c01HighFirst),           // Wonder Boy in Monster World
        ("00001211", Sega, X24c01HighFirst),          // Sports Talk Baseball
        ("00004076", Sega, X24c01HighFirst),          // Honoo no Toukyuuji Dodge Danpei
        ("G-4524", Sega, X24c01HighFirst),            // Ninja Burai Densetsu
        ("00054503", Sega, X24c01HighFirst),          // Game Toshokan
        ("T-81033", Acclaim2M, C02),                  // NBA Jam, Japan
        ("T-081326", Acclaim2M, C02),                 // NBA Jam
        ("T-081276", Acclaim4M, C02),                 // NFL Quarterback Club
        ("T-81406", Acclaim4M, C04),                  // NBA Jam Tournament Edition
        ("T-081586", Acclaim4M, C16),                 // NFL Quarterback Club 96
        ("T-81476", Acclaim4M, C65),                  // Frank Thomas Big Hurt Baseball
        ("T-81576", Acclaim4M, C65),                  // College Slam
        ("T-120106", Codemasters, C08),               // Brian Lara Cricket
        ("T-120096", Codemasters, C16),               // Micro Machines 2
        ("T-120146", Codemasters, C65),               // Brian Lara Cricket 96
        ("DNLD\x16\u{8B}", Codemasters, C08),         // Micro Machines Military
        ("DNLD\x16\x5E", Codemasters, C16),           // Micro Machines Turbo Tournament 96
    ]
};

/// An EEPROM and how it is connected
#[derive(Debug, Clone)]
pub struct SerialEeprom {
    chip: Eeprom24c,
    board: Board,
    /// What the program sends, which stays in the latches
    clock: bool,
    data: bool,
    /// Acclaim, 4 MB: the EEPROM is there and not the ROM
    is_visible: bool,
    /// What the save file has
    saved: Vec<u8>,
}

impl SerialEeprom {
    /// Find out whether the game has one.
    pub fn detect(rom: &[u8]) -> Option<Self> {
        let header = rom.get(0x180..0x1BC)?;
        let long = |at: usize| u32::from_be_bytes([0, 1, 2, 3].map(|i| header[at + i]));
        let declares_memory = header[0x30..].starts_with(b"RA");
        let size = long(0x38).wrapping_sub(long(0x34));
        let has_code = |code: &[u8]| header[..0x10].windows(code.len()).any(|part| part == code);
        // These have no product code, but the stack pointer and the checksum are
        // their own.
        let unnamed = has_code(b"00000000").then(|| [&rom[..4], &header[0x0E..0x10]].concat());
        let is_game = |code: &str| {
            if code.starts_with("DNLD") {
                let code: Vec<u8> = code.chars().map(|c| c as u8).collect();
                return unnamed.as_ref() == Some(&code);
            }
            has_code(code.as_bytes()) && !(code.starts_with(' ') && declares_memory && size > 2)
        };
        let known = GAMES.iter().find(|(code, ..)| is_game(code));
        if let Some(&(_, board, kind)) = known {
            return Some(Self::new(board, kind));
        }
        // Headers with a serial EEPROM: type $E8 or $40, or a single byte
        let is_serial = header[0x32] == 0xE8 || header[0x33] == 0x40 || size < 2;
        let is_valid = (0x20_0000..0x40_0000).contains(&long(0x34));
        (declares_memory && is_serial && is_valid)
            .then(|| Self::new(Board::Sega, Kind::X24c01HighFirst))
    }

    fn new(board: Board, kind: Kind) -> Self {
        let chip = Eeprom24c::new(kind);
        Self {
            saved: chip.data().to_vec(),
            chip,
            board,
            clock: true,
            data: true,
            is_visible: board != Board::Acclaim4M,
        }
    }

    pub fn power_cycle(&mut self) {
        self.chip.power_cycle();
        (self.clock, self.data) = (true, true);
        self.is_visible = self.board != Board::Acclaim4M;
    }

    /// Read a word, if the chip is there
    pub fn read(&self, addr: u32) -> Option<u16> {
        let is_here = match self.board {
            Board::Acclaim4M => addr >> 20 == 2 && self.is_visible,
            Board::Codemasters => addr >> 19 == 7,
            _ => addr >> 21 == 1,
        };
        let bit = self.chip.driven_line(self.data) as u16;
        is_here.then_some(match self.board {
            Board::Sega | Board::Acclaim4M => bit,
            Board::Acclaim2M => bit << 1,
            Board::ElectronicArts => bit << 7,
            // Lines of pads, on boards with sockets for them
            Board::Codemasters => 0x7F7F | bit << 7,
        })
    }

    pub fn write_word(&mut self, addr: u32, val: u16) {
        match self.board {
            Board::Acclaim4M if addr >> 20 == 2 => self.is_visible = val & 1 == 0,
            _ => self.write_byte(addr | 1, val as u8),
        }
    }

    pub fn write_byte(&mut self, addr: u32, val: u8) {
        let is_low = addr & 1 != 0;
        let bit = |bit: u8| val >> bit & 1 != 0;
        let lines = match self.board {
            Board::Sega if addr >> 21 == 1 && is_low => (bit(1), bit(0)),
            Board::ElectronicArts if addr >> 21 == 1 && is_low => (bit(6), bit(7)),
            Board::Acclaim2M if addr >> 21 == 1 => (bit(1), bit(0)),
            Board::Acclaim4M if addr >> 20 == 2 && is_low => (self.clock, bit(0)),
            Board::Acclaim4M if addr >> 20 == 2 => (bit(0), self.data),
            Board::Codemasters if addr >> 19 == 6 => (bit(1), bit(0)),
            _ => return,
        };
        (self.clock, self.data) = lines;
        self.chip.set_lines(self.clock, self.data);
    }

    // --- Saves ---

    pub fn modified(&self) -> Option<&[u8]> {
        (self.chip.data() != self.saved).then(|| self.chip.data())
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.chip.data().to_vec();
    }

    /// Fill the chip from a file. An empty one stands for a new file and changes
    /// nothing.
    pub fn load(&mut self, data: &[u8]) {
        for (target, &byte) in self.chip.data_mut().iter_mut().zip(data) {
            *target = byte;
        }
        self.mark_saved();
    }

    // --- Save states ---

    pub fn chip(&self) -> &Eeprom24c {
        &self.chip
    }

    /// Take the chip of a save state. One of another kind is ignored.
    pub fn set_chip(&mut self, chip: Eeprom24c) {
        if chip.is_valid(self.chip.kind()) {
            self.chip = chip;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cartridge::Cartridge;

    fn rom(product: &[u8]) -> Vec<u8> {
        let mut rom = vec![0x11; 0x30_0000];
        rom[0x180..0x1C0].fill(b' ');
        rom[0x180..0x180 + product.len()].copy_from_slice(product);
        rom
    }

    /// Where the lines are: address and bit of clock, data in and data out
    type Lines = [(u32, u8); 3];

    struct Program {
        cartridge: Cartridge,
        lines: Lines,
    }

    impl Program {
        fn set(&mut self, clock: u8, data: u8) {
            let [(clock_at, clock_bit), (data_at, data_bit), _] = self.lines;
            if clock_at == data_at {
                let value = clock << clock_bit | data << data_bit;
                self.cartridge.write_byte(clock_at, value);
            } else {
                self.cartridge.write_byte(clock_at, clock << clock_bit);
                self.cartridge.write_byte(data_at, data << data_bit);
            }
        }

        fn line(&self) -> u8 {
            let (at, bit) = self.lines[2];
            (self.cartridge.read_word(at) >> bit & 1) as u8
        }

        fn start(&mut self) {
            self.set(0, 1);
            self.set(1, 1);
            self.set(1, 0);
            self.set(0, 0);
        }

        fn stop(&mut self) {
            self.set(0, 0);
            self.set(1, 0);
            self.set(1, 1);
        }

        fn send(&mut self, byte: u8) {
            for place in (0..8).rev() {
                let bit = byte >> place & 1;
                self.set(0, bit);
                self.set(1, bit);
                self.set(0, bit);
            }
            self.set(0, 1);
            self.set(1, 1);
            assert_eq!(self.line(), 0, "confirmed");
            self.set(0, 1);
        }

        fn receive(&mut self) -> u8 {
            let mut byte = 0;
            for _ in 0..8 {
                self.set(1, 1);
                byte = byte << 1 | self.line();
                self.set(0, 1);
            }
            self.set(1, 1);
            self.set(0, 1);
            byte
        }
    }

    #[test]
    fn games_write_and_read_their_saves() {
        let games: [(&[u8], &[u8], usize, Lines); 5] = [
            (
                b"GM MK-1215 -00",
                &[0x23 << 1],
                0x23,
                [(0x20_0001, 1), (0x20_0001, 0), (0x20_0000, 0)],
            ),
            (
                b"GM T-50396 -00",
                &[0x23 << 1],
                0x23,
                [(0x20_0001, 6), (0x20_0001, 7), (0x20_0000, 7)],
            ),
            (
                b"GM T-081326 00",
                &[0xA0, 0x23],
                0x23,
                [(0x20_0001, 1), (0x20_0001, 0), (0x20_0000, 1)],
            ),
            (
                b"GM T-81576 -00",
                &[0xA0, 0x12, 0x34],
                0x1234,
                [(0x20_0000, 0), (0x20_0001, 0), (0x20_0000, 0)],
            ),
            (
                b"GM T-120096-50",
                &[0xA4, 0x23],
                0x223,
                [(0x30_0001, 1), (0x30_0001, 0), (0x38_0000, 7)],
            ),
        ];
        for (product, address, place, lines) in games {
            let mut program = Program {
                cartridge: Cartridge::new(&rom(product)),
                lines,
            };
            if product == b"GM T-81576 -00" {
                assert_eq!(program.cartridge.read_word(0x20_0000), 0x1111, "ROM");
                program.cartridge.write_word(0x20_0000, 0);
            }
            assert!(program.cartridge.has_save_ram());
            assert!(program.cartridge.modified_save().is_none());
            program.start();
            for &byte in address.iter().chain(&[0x5A]) {
                program.send(byte);
            }
            program.stop();
            let save = program.cartridge.modified_save().unwrap().to_vec();
            assert_eq!(save[place], 0x5A);

            let mut other = Program {
                cartridge: Cartridge::new(&rom(product)),
                lines,
            };
            other.cartridge.load_save(&save);
            assert!(other.cartridge.modified_save().is_none());
            other.cartridge.write_word(0x20_0000, 0);
            other.start();
            if address.len() > 1 {
                address.iter().for_each(|&byte| other.send(byte));
                other.start();
            }
            other.send(address[0] | 1);
            assert_eq!(other.receive(), 0x5A);
        }
    }

    #[test]
    fn found_in_the_header() {
        let kind = |rom: &[u8]| SerialEeprom::detect(rom).map(|e| (e.board, e.chip.kind()));
        let mut data = rom(b"GM 12345678-00");
        assert_eq!(kind(&data), None);
        data[0x1B0..0x1BC].copy_from_slice(b"RA\xE8\x40\x00\x20\x00\x01\x00\x20\x00\x01");
        assert_eq!(kind(&data), Some((Board::Sega, Kind::X24c01HighFirst)));
        data[0x1B0..0x1BC].copy_from_slice(b"RA\xF8\x20\x00\x20\x00\x01\x00\x20\x3F\xFF");
        assert_eq!(kind(&data), None);
        // A game that was changed for RAM
        data[0x180..0x18E].copy_from_slice(b"GM T-12046 -00");
        assert_eq!(kind(&data), None);
        data[0x1B0..0x1BC].fill(b' ');
        assert_eq!(kind(&data), Some((Board::Sega, Kind::X24c01HighFirst)));
        // Without a product code
        data[..4].copy_from_slice(b"DNLD");
        data[0x180..0x190].copy_from_slice(b"GM 00000000-00\x16\x8B");
        assert_eq!(kind(&data), Some((Board::Codemasters, Kind::C08)));
    }
}
