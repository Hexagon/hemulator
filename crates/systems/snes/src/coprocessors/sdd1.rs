//! S-DD1: unpacks pictures while a DMA copies them (Star Ocean, Street Fighter
//! Alpha 2)
//!
//! The chip sits between the console and the ROM. It chooses which megabytes of the
//! ROM are in banks $C0-$FF, and it watches the DMA channels: when one that a program
//! has marked reads its address, it gets unpacked data instead of the ROM.
//!
//! | Register | Function |
//! |----------|----------|
//! | $4800 | Channels that may unpack |
//! | $4801 | Channels that unpack in their next transfer. The chip clears the bits. |
//! | $4804-$4807 | Megabyte in banks $C0-$CF, $D0-$DF, $E0-$EF and $F0-$FF |
//!
//! The data is a series of bits from an adaptive Golomb code: neighboring bits of
//! the same plane choose one of 32 contexts, and each context follows how well it has
//! guessed so far.
//!
//! # References
//!
//! - ares and Snes9x, whose decoders Andreas Naive and Brad Martin found out. The test
//!   compares with the output of the latter.
//! - [fullsnes S-DD1](https://problemkaputt.de/fullsnes.htm#snescartsdd1datadecompressor)

use super::{ChipType, EnhancementChip};
use emu_core::serde_state::blob;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MEGABYTE: usize = 0x10_0000;

/// State of a context by how well it guesses: which code it uses, and the next state
/// after a run without and with a wrong guess
const EVOLUTION: [(u8, u8, u8); 33] = [
    (0, 25, 25),
    (0, 2, 1),
    (0, 3, 1),
    (0, 4, 2),
    (0, 5, 3),
    (1, 6, 4),
    (1, 7, 5),
    (1, 8, 6),
    (1, 9, 7),
    (2, 10, 8),
    (2, 11, 9),
    (2, 12, 10),
    (2, 13, 11),
    (3, 14, 12),
    (3, 15, 13),
    (3, 16, 14),
    (3, 17, 15),
    (4, 18, 16),
    (4, 19, 17),
    (5, 20, 18),
    (5, 21, 19),
    (6, 22, 20),
    (6, 23, 21),
    (7, 24, 22),
    (7, 24, 23),
    (0, 26, 1),
    (1, 27, 2),
    (2, 28, 4),
    (3, 29, 8),
    (4, 30, 12),
    (5, 31, 16),
    (6, 32, 18),
    (7, 24, 22),
];

/// Bits left of a code word: right guesses, and then maybe a wrong one
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Run {
    right: u8,
    ends_wrong: bool,
}

/// How the pictures have their planes
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
enum Planes {
    #[default]
    Two,
    Eight,
    Four,
    /// Mode 7: a byte is a pixel.
    Chunky,
}

/// Unpacks one block of data
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Decoder {
    /// Where the next bits are
    address: u32,
    bit: u32,
    planes: Planes,
    /// Which bits around the new one choose the context
    neighbors: u8,
    /// One for each code
    runs: [Run; 8],
    /// Of each context: how well it guesses, and what it guesses
    contexts: [(u8, bool); 32],
    plane: u8,
    bits_done: u8,
    /// Last bits of each plane, the newest in bit 0
    history: [u16; 8],
    /// Two planes are unpacked at once, and this is the byte of the second.
    second: Option<u8>,
}

impl Decoder {
    fn new(address: u32, read: &impl Fn(u32) -> u8) -> Self {
        let header = read(address);
        let (planes, plane) = match header >> 6 {
            0 => (Planes::Two, 1),
            1 => (Planes::Eight, 7),
            2 => (Planes::Four, 3),
            _ => (Planes::Chunky, 0),
        };
        Self {
            address,
            bit: 4,
            planes,
            plane,
            neighbors: header >> 4 & 3,
            ..Self::default()
        }
    }

    /// Read a code word: a 0 is a whole run of right guesses. After a 1 there are
    /// `code` bits that tell how long the run is until the wrong one.
    fn next_run(&mut self, code: u8, read: &impl Fn(u32) -> u8) -> Run {
        let bits = u16::from_be_bytes([read(self.address), read(self.address + 1)]);
        let bits = bits << self.bit;
        let ends_wrong = bits & 0x8000 != 0;
        let right = if ends_wrong {
            // The lowest bit comes first, and all are inverted.
            let length = !(bits >> 7) as u8;
            length.reverse_bits() & ((1 << code) - 1) as u8
        } else {
            1 << code
        };
        self.bit += 1 + if ends_wrong { code as u32 } else { 0 };
        self.address += self.bit / 8;
        self.bit %= 8;
        Run { right, ends_wrong }
    }

    fn bit_in_context(&mut self, context: usize, read: &impl Fn(u32) -> u8) -> bool {
        let (state, guess) = self.contexts[context];
        let (code, after_right, after_wrong) = EVOLUTION[state as usize];
        let mut run = self.runs[code as usize];
        if run.right == 0 && !run.ends_wrong {
            run = self.next_run(code, read);
        }
        let is_wrong = run.right == 0;
        if is_wrong {
            run.ends_wrong = false;
        } else {
            run.right -= 1;
        }
        self.runs[code as usize] = run;
        if run.right == 0 && !run.ends_wrong {
            self.contexts[context] = if is_wrong {
                (after_wrong, guess ^ (state < 2))
            } else {
                (after_right, guess)
            };
        }
        guess ^ is_wrong
    }

    fn next_bit(&mut self, read: &impl Fn(u32) -> u8) -> bool {
        let starts_tile_part = self.bits_done & 0x7F == 0;
        match self.planes {
            Planes::Chunky => self.plane = self.bits_done & 7,
            planes => {
                self.plane ^= 1;
                match planes {
                    Planes::Eight if starts_tile_part => self.plane = (self.plane + 2) & 7,
                    Planes::Four if starts_tile_part => self.plane ^= 2,
                    _ => {}
                }
            }
        }
        let history = self.history[self.plane as usize];
        let (above, before) = match self.neighbors {
            0 => (0x1C0, 1),
            1 => (0x180, 1),
            2 => (0x0C0, 1),
            _ => (0x180, 3),
        };
        let context = (self.plane as u16 & 1) << 4 | (history & above) >> 5 | history & before;
        let bit = self.bit_in_context(context as usize, read);
        self.history[self.plane as usize] = history << 1 | bit as u16;
        self.bits_done = self.bits_done.wrapping_add(1);
        bit
    }

    fn next_byte(&mut self, read: &impl Fn(u32) -> u8) -> u8 {
        if let Some(byte) = self.second.take() {
            return byte;
        }
        if self.planes == Planes::Chunky {
            return (0..8).fold(0, |byte, bit| byte | (self.next_bit(read) as u8) << bit);
        }
        let mut bytes = [0; 2];
        for _ in 0..8 {
            for byte in &mut bytes {
                *byte = *byte << 1 | self.next_bit(read) as u8;
            }
        }
        self.second = Some(bytes[1]);
        bytes[0]
    }
}

/// A DMA that gets unpacked data
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Transfer {
    address: u32,
    decoder: Decoder,
}

#[derive(Serialize, Deserialize)]
struct State {
    #[serde(with = "blob")]
    ram: Vec<u8>,
    allowed: u8,
    wanted: u8,
    banks: [u8; 4],
    transfer: Option<Transfer>,
}

pub struct Sdd1 {
    rom: Vec<u8>,
    state: State,
}

impl Sdd1 {
    pub fn new(rom: Vec<u8>, ram_size: usize) -> Self {
        Self {
            rom,
            state: State {
                ram: vec![0; ram_size],
                allowed: 0,
                wanted: 0,
                banks: [0, 1, 2, 3],
                transfer: None,
            },
        }
    }

    fn rom_byte(&self, offset: usize) -> u8 {
        self.rom[offset % self.rom.len()]
    }

    /// What is in banks $C0-$FF
    fn banked_byte(rom: &[u8], banks: [u8; 4], addr: u32) -> u8 {
        let bank = banks[addr as usize >> 20 & 3] as usize & 0xF;
        rom[(bank * MEGABYTE + addr as usize % MEGABYTE) % rom.len()]
    }

    fn ram_index(&self, addr: u32) -> Option<usize> {
        let (bank, offset) = (addr >> 16 & 0x7F, addr as usize & 0xFFFF);
        let index = match (bank, offset) {
            (0x00..=0x3F, 0x6000..=0x7FFF) => offset - 0x6000,
            (0x70..=0x73, 0x0000..=0x7FFF) if addr >> 23 == 0 => {
                (bank as usize - 0x70) * 0x8000 + offset
            }
            _ => return None,
        };
        (!self.state.ram.is_empty()).then(|| index % self.state.ram.len())
    }
}

impl EnhancementChip for Sdd1 {
    fn read(&mut self, addr: u32) -> u8 {
        if let Some(index) = self.ram_index(addr) {
            return self.state.ram[index];
        }
        let state = &mut self.state;
        let (bank, offset) = (addr >> 16, addr as usize & 0xFFFF);
        match (bank, offset) {
            (0xC0.., _) => {
                let (rom, banks) = (&self.rom, state.banks);
                let read = |addr| Self::banked_byte(rom, banks, addr);
                match &mut state.transfer {
                    Some(transfer) if transfer.address == addr => transfer.decoder.next_byte(&read),
                    _ => read(addr),
                }
            }
            (_, 0x8000..) => {
                let mut bank = bank as usize & 0x3F;
                // Bit 7 repeats the first megabyte in the second.
                let register = if addr >> 23 == 0 { 1 } else { 3 };
                if state.banks[register] & 0x80 != 0 {
                    bank &= 0x1F;
                }
                self.rom_byte(bank * 0x8000 + (offset - 0x8000))
            }
            (_, 0x4800) => state.allowed,
            (_, 0x4801) => state.wanted,
            (_, 0x4804..=0x4807) => state.banks[offset - 0x4804],
            _ => 0,
        }
    }

    fn write(&mut self, addr: u32, value: u8) {
        if let Some(index) = self.ram_index(addr) {
            self.state.ram[index] = value;
        } else if addr >> 22 & 1 == 0 {
            match addr as usize & 0xFFFF {
                0x4800 => self.state.allowed = value,
                0x4801 => self.state.wanted = value,
                offset @ 0x4804..=0x4807 => self.state.banks[offset - 0x4804] = value & 0x8F,
                _ => {}
            }
        }
    }

    fn reset(&mut self) {
        let ram = std::mem::take(&mut self.state.ram);
        *self = Self::new(std::mem::take(&mut self.rom), 0);
        self.state.ram = ram;
    }

    fn chip_type(&self) -> ChipType {
        ChipType::Sdd1
    }

    fn save_state(&self) -> Result<Value, serde_json::Error> {
        serde_json::to_value(&self.state)
    }

    fn load_state(&mut self, state: &Value) -> Result<(), String> {
        let state = State::deserialize(state).map_err(|e| format!("Invalid S-DD1 state: {e}"))?;
        let has_valid_decoder = state.transfer.as_ref().is_none_or(|transfer| {
            let decoder = &transfer.decoder;
            decoder.bit < 8
                && decoder.plane < 8
                && decoder.contexts.iter().all(|&(state, _)| state < 33)
        });
        if state.ram.len() != self.state.ram.len() || !has_valid_decoder {
            return Err("Invalid S-DD1 state".to_string());
        }
        self.state = state;
        Ok(())
    }

    fn board_ram(&self) -> Option<&[u8]> {
        Some(&self.state.ram)
    }

    fn board_ram_mut(&mut self) -> Option<&mut [u8]> {
        Some(&mut self.state.ram)
    }

    fn maps_address(&self, addr: u32) -> bool {
        match (addr >> 16 & 0xFF, addr & 0xFFFF) {
            (0xC0.., _) => true,
            (0x00..=0x3F | 0x80..=0xBF, 0x8000..) => true,
            (0x00..=0x3F | 0x80..=0xBF, 0x4800..=0x4807) => true,
            _ => self.ram_index(addr).is_some(),
        }
    }

    fn dma_starts(&mut self, channel: usize, addr: u32) {
        let state = &mut self.state;
        if state.allowed & state.wanted & 1 << channel != 0 && addr >> 22 == 3 {
            state.wanted &= !(1 << channel);
            let read = |addr| Self::banked_byte(&self.rom, state.banks, addr);
            state.transfer = Some(Transfer {
                address: addr,
                decoder: Decoder::new(addr, &read),
            });
        }
    }

    fn dma_ends(&mut self) {
        self.state.transfer = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block of random bytes, some of which are 0, with a header
    fn packed(header: u8) -> Vec<u8> {
        let mut random = 0x1234_5678_u32;
        let mut data: Vec<u8> = (0..4112)
            .map(|i| {
                random ^= random << 13;
                random ^= random >> 17;
                random ^= random << 5;
                let is_zero = (64..1024).contains(&i) && random >> 8 & 3 != 0;
                if is_zero {
                    0
                } else {
                    random as u8
                }
            })
            .collect();
        data[0] = header << 4 | data[0] & 0xF;
        data
    }

    fn board(data: &[u8]) -> Sdd1 {
        let mut rom = vec![0; 2 * MEGABYTE];
        rom[MEGABYTE + 0x100..][..data.len()].copy_from_slice(data);
        Sdd1::new(rom, 0x2000)
    }

    #[test]
    fn unpacks_like_snes9x() {
        // The hash (FNV-1a) of 2048 bytes for each header, from the decoder of Snes9x
        let expected = [
            0x49B3_5F32_u32,
            0xA876_578D,
            0xD86D_10AF,
            0xA26E_35D1,
            0x5E57_2899,
            0x5CAD_42F2,
            0xAE09_C067,
            0x8857_40F8,
            0xEF4A_339D,
            0x00DE_C4CE,
            0xAB0F_F872,
            0x9180_9E56,
            0x0902_F732,
            0xBEEB_F002,
            0x2010_0D60,
            0x49BD_9F3C,
        ];
        for (header, expected) in expected.into_iter().enumerate() {
            let mut chip = board(&packed(header as u8));
            chip.write(0x00_4800, 0x02);
            chip.write(0x00_4801, 0x02);
            chip.dma_starts(1, 0xD0_0100);
            let hash = (0..2048).fold(0x811C_9DC5_u32, |hash, _| {
                (hash ^ chip.read(0xD0_0100) as u32).wrapping_mul(0x0100_0193)
            });
            assert_eq!(hash, expected, "header {header:X}");
            assert_eq!(chip.read(0x00_4801), 0, "only one transfer");
        }
    }

    #[test]
    fn other_transfers_read_the_rom() {
        let data = packed(0);
        let mut chip = board(&data);
        chip.write(0x00_4800, 0x02);
        chip.write(0x00_4801, 0x02);
        chip.dma_starts(0, 0xD0_0100);
        assert_eq!(chip.read(0xD0_0100), data[0]);
        chip.dma_starts(1, 0xD0_0100);
        assert_eq!(chip.read(0xD0_0101), data[1], "another address");
        chip.dma_ends();
        assert_eq!(chip.read(0xD0_0100), data[0]);
    }

    #[test]
    fn banks_and_ram() {
        let mut chip = board(&[0x42]);
        assert_eq!(chip.read(0xD0_0100), 0x42);
        assert_eq!(chip.read(0x22_8100 - 0x2_0000), 0x42, "32 KB banks");
        chip.write(0x80_4804, 1);
        assert_eq!(chip.read(0xC0_0100), 0x42);
        chip.write(0x00_4805, 0x80);
        assert_eq!(chip.read(0x20_8100), 0, "the first megabyte again");
        chip.write(0x00_6005, 7);
        assert_eq!(chip.read(0x70_0005), 7);
        assert_eq!(chip.board_ram().map(|ram| ram[5]), Some(7));
    }

    #[test]
    fn save_state_continues_a_transfer() {
        let mut chip = board(&packed(4));
        chip.write(0x00_4800, 1);
        chip.write(0x00_4801, 1);
        chip.dma_starts(0, 0xD0_0100);
        (0..77).for_each(|_| {
            chip.read(0xD0_0100);
        });
        let mut other = board(&packed(4));
        other.load_state(&chip.save_state().unwrap()).unwrap();
        for _ in 0..500 {
            assert_eq!(other.read(0xD0_0100), chip.read(0xD0_0100));
        }
    }
}
