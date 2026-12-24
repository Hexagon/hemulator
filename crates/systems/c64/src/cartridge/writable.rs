//! Cartridges with memory that programs can write to

use super::{read_bank, Board, Images, Mapping, BANK_SIZE};
use emu_core::eeprom_93c::Eeprom93c;
use emu_core::flash_29f0x0::{Flash, Model};
use emu_core::serde_state::blob;
use serde::{Deserialize, Serialize};

/// EasyFlash: two flash memories of 512 KB and 256 bytes of RAM
///
/// Registers: bank at $DE00 and mode at $DE02 (bit 0 GAME, bit 1 EXROM, both
/// inverted, bit 2 use bit 0 instead of the jumper, bit 7 LED). RAM is at
/// $DF00.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EasyFlash {
    low: Flash,
    high: Flash,
    #[serde(with = "blob")]
    ram: Vec<u8>,
    bank: u8,
    mode: u8,
}

impl EasyFlash {
    pub fn new(images: Images) -> Self {
        Self {
            low: Flash::new(Model::Am29F040B, &images.low),
            high: Flash::new(Model::Am29F040B, &images.high),
            ram: vec![0; 0x100],
            bank: 0,
            mode: 0,
        }
    }

    #[inline]
    fn location(&self, addr: u16) -> usize {
        (self.bank as usize * BANK_SIZE) | (addr as usize & (BANK_SIZE - 1))
    }
}

impl Board for EasyFlash {
    fn mapping(&self) -> Mapping {
        Mapping {
            // The jumper is set to start the cartridge
            game: self.mode & 0x05 == 0x04,
            exrom: self.mode & 0x02 == 0,
        }
    }

    fn reset(&mut self, _now: u64) {
        self.bank = 0;
        self.mode = 0;
        self.low.reset();
        self.high.reset();
    }

    #[inline]
    fn low(&self, addr: u16) -> Option<u8> {
        Some(self.low.peek(self.location(addr)))
    }

    #[inline]
    fn high(&self, addr: u16) -> Option<u8> {
        Some(self.high.peek(self.location(addr)))
    }

    fn low_accessed(&mut self, _addr: u16, now: u64) {
        self.low.accessed(now);
    }

    fn high_accessed(&mut self, _addr: u16, now: u64) {
        self.high.accessed(now);
    }

    fn low_write(&mut self, addr: u16, val: u8, now: u64) -> bool {
        if self.mapping() == Mapping::ULTIMAX {
            self.low.write(self.location(addr), val, now);
        }
        false
    }

    fn high_write(&mut self, addr: u16, val: u8, now: u64) -> bool {
        if self.mapping() == Mapping::ULTIMAX {
            self.high.write(self.location(addr), val, now);
        }
        false
    }

    fn io_peek(&self, addr: u16) -> Option<u8> {
        (addr >= 0xDF00).then(|| self.ram[addr as usize & 0xFF])
    }

    fn io_write(&mut self, addr: u16, val: u8, _now: u64) {
        if addr >= 0xDF00 {
            self.ram[addr as usize & 0xFF] = val;
        } else if addr & 2 == 0 {
            self.bank = val & 0x3F;
        } else {
            self.mode = val;
        }
    }
}

/// Pagefox: 64 KB of ROM and 32 KB of RAM in banks of 16 KB
///
/// Register at $DE80: bit 1 bank, bit 2-3 chip (two ROMs, RAM, nothing), bit
/// 4 switches the ROM off. Writes to the RAM do not need it switched on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pagefox {
    #[serde(with = "blob")]
    low: Vec<u8>,
    #[serde(with = "blob")]
    high: Vec<u8>,
    #[serde(with = "blob")]
    ram: Vec<u8>,
    register: u8,
}

impl Pagefox {
    pub fn new(images: Images) -> Self {
        Self {
            low: images.low,
            high: images.high,
            ram: vec![0; 4 * BANK_SIZE],
            register: 0,
        }
    }

    fn chip(&self) -> u8 {
        self.register >> 2 & 3
    }

    fn read(&self, rom: &[u8], high: usize, addr: u16) -> Option<u8> {
        let bank = self.register as usize >> 1 & 1;
        match self.chip() {
            2 => Some(read_bank(&self.ram, bank * 2 + high, addr)),
            3 => None,
            chip => Some(read_bank(rom, chip as usize * 2 + bank, addr)),
        }
    }

    fn write(&mut self, high: usize, addr: u16, val: u8) {
        if self.chip() == 2 {
            let bank = (self.register as usize >> 1 & 1) * 2 + high;
            self.ram[(bank * BANK_SIZE) | (addr as usize & (BANK_SIZE - 1))] = val;
        }
    }
}

impl Board for Pagefox {
    fn mapping(&self) -> Mapping {
        if self.register & 0x10 == 0 {
            Mapping::ROM_16K
        } else {
            Mapping::OFF
        }
    }

    fn reset(&mut self, _now: u64) {
        self.register = 0;
    }

    fn low(&self, addr: u16) -> Option<u8> {
        self.read(&self.low, 0, addr)
    }

    fn high(&self, addr: u16) -> Option<u8> {
        self.read(&self.high, 1, addr)
    }

    fn low_write(&mut self, addr: u16, val: u8, _now: u64) -> bool {
        self.write(0, addr, val);
        false
    }

    fn high_write(&mut self, addr: u16, val: u8, _now: u64) -> bool {
        self.write(1, addr, val);
        false
    }

    fn sees_all_writes(&self) -> bool {
        true
    }

    fn io_write(&mut self, addr: u16, val: u8, _now: u64) {
        if (0xDE80..0xDF00).contains(&addr) {
            self.register = val;
        }
    }
}

/// GMod2: 512 KB of flash memory and an EEPROM of 2 KB for the saves of games
///
/// Register at $DE00: bit 0-5 bank, bit 6 switches the ROM off and selects the
/// EEPROM, whose data and clock inputs are bit 4 and 5. Its output is bit 7 of
/// reads. Bit 7 allows writes to the flash memory, which only tools for the
/// cartridge do. They are not supported.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Gmod2 {
    #[serde(with = "blob")]
    rom: Vec<u8>,
    eeprom: Eeprom93c,
    register: u8,
}

impl Gmod2 {
    pub fn new(images: Images) -> Self {
        Self {
            rom: images.low,
            eeprom: Eeprom93c::new_93c86(),
            register: 0,
        }
    }

    fn is_eeprom_selected(&self) -> bool {
        self.register & 0x40 != 0
    }

    /// Contents of the EEPROM
    pub fn save_data(&self) -> Vec<u8> {
        self.eeprom.save().collect()
    }

    pub fn load_save_data(&mut self, data: &[u8]) {
        self.eeprom.load(data);
    }
}

impl Board for Gmod2 {
    fn mapping(&self) -> Mapping {
        if self.is_eeprom_selected() {
            Mapping::OFF
        } else {
            Mapping::ROM_8K
        }
    }

    fn reset(&mut self, now: u64) {
        self.io_write(0xDE00, 0, now);
    }

    #[inline]
    fn low(&self, addr: u16) -> Option<u8> {
        Some(read_bank(&self.rom, self.register as usize & 0x3F, addr))
    }

    fn high(&self, _addr: u16) -> Option<u8> {
        None
    }

    fn io_peek(&self, addr: u16) -> Option<u8> {
        (addr < 0xDF00 && self.is_eeprom_selected()).then(|| (self.eeprom.output() as u8) << 7)
    }

    fn io_write(&mut self, addr: u16, val: u8, _now: u64) {
        if addr < 0xDF00 {
            self.register = val;
            let [select, clock, data] = [0x40, 0x20, 0x10].map(|bit| val & bit != 0);
            self.eeprom.set_pins(select, clock, data);
        }
    }
}
