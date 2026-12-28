//! What programs for copiers by Front Fareast expect (6, 8 and 17). A copier loaded a
//! game from a disk into its RAM, and the games were changed to work with its registers.

use super::banks::Banks;
use super::horizontal_if;
use crate::cartridge::Mirroring;
use crate::ppu::Ppu;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Ffe {
    /// How the last value written to the ROM chooses the banks (0-7)
    mode: u8,
    latch: u8,
    /// Each part of 8 KB has a bank of its own.
    has_small_banks: bool,
    /// At $5000. Some games have their added code there.
    ram: Vec<u8>,
    counter: u16,
    on: bool,
    pub irq: bool,
}

/// The pattern RAM of the copier
pub const CHR_RAM: usize = 0x8000;
/// The RAM at $5000
const RAM: usize = 0x1000;
/// Where some games have their added code
pub const CODE: u16 = 0x5D00;

impl Ffe {
    pub fn power_on(&mut self, number: u16, banks: &mut Banks) {
        let ram = std::mem::take(&mut self.ram);
        *self = Self {
            ram: if ram.is_empty() { vec![0; RAM] } else { ram },
            ..Self::default()
        };
        if number == 17 {
            return banks.set_prg(0x8000, 32, -1);
        }
        self.mode = if number == 6 { 1 } else { 4 };
        self.select_prg(banks);
    }

    /// The modes imitate the boards of the first cartridges.
    fn select_prg(&self, banks: &mut Banks) {
        let v = self.latch as i32;
        let (first, second) = match self.mode {
            0 => (v & 7, 7),
            1 => (v >> 2 & 0xF, 7),
            2 => (v & 0xF, 15),
            3 => (15, v & 0xF),
            4 => (v >> 3 & 6, v >> 3 & 6 | 1),
            _ => (6, 7),
        };
        banks.set_prg(0x8000, 16, first);
        banks.set_prg(0xC000, 16, second);
    }

    pub fn write(
        &mut self,
        number: u16,
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        let v = value as i32;
        match address {
            0x42FC..=0x42FF => {
                let bit = value & 0x10 != 0;
                ppu.set_mirroring(match (address & 1, bit) {
                    (0, false) => Mirroring::SingleScreenLower,
                    (0, true) => Mirroring::SingleScreenUpper,
                    _ => horizontal_if(bit),
                });
                if number != 17 {
                    self.mode = value >> 5;
                    if !self.has_small_banks {
                        self.select_prg(banks);
                    }
                }
            }
            0x43FE | 0x43FF if number != 17 => {
                self.has_small_banks = true;
                banks.set_chr(ppu, 0, 8, v & 3);
            }
            0x5000..=0x5FFF => self.ram[address as usize & (RAM - 1)] = value,
            0x8000.. if self.has_small_banks => banks.set_prg(address & 0xE000, 8, v >> 2),
            0x4501 => (self.on, self.irq) = (false, false),
            0x4502 => {
                self.counter = self.counter & 0xFF00 | value as u16;
                self.irq = false;
            }
            0x4503 => {
                self.counter = self.counter & 0xFF | (value as u16) << 8;
                (self.on, self.irq) = (true, false);
            }
            0x4504..=0x4507 if number == 17 => {
                banks.set_prg(0x8000 + (address - 0x4504) * 0x2000, 8, v);
            }
            0x4510..=0x4517 if number == 17 => {
                banks.set_chr(ppu, (address as usize - 0x4510) * 0x400, 1, v);
            }
            0x8000.. if number != 17 => {
                self.latch = value;
                self.select_prg(banks);
                if matches!(self.mode, 1 | 4..) {
                    let is_wide = self.mode >= 4 && !banks.has_chr_ram();
                    banks.set_chr(ppu, 0, 8, if is_wide { v } else { v & 3 });
                }
            }
            _ => {}
        }
    }

    pub fn read(&self, address: u16) -> Option<u8> {
        let is_ram = (0x5000..0x6000).contains(&address);
        is_ram.then(|| self.ram[address as usize & (RAM - 1)])
    }

    pub fn load_code(&mut self, code: &[u8]) {
        self.ram[CODE as usize & (RAM - 1)..][..code.len()].copy_from_slice(code);
    }

    pub fn clock(&mut self, cycles: u32) {
        if !self.on {
            return;
        }
        let (counter, is_over) = self.counter.overflowing_add(cycles as u16);
        self.counter = counter;
        if is_over {
            (self.on, self.irq) = (false, true);
        }
    }
}
