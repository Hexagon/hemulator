//! The memory of a cartridge and which banks of it the console sees

use super::flash::Flash;
use crate::cartridge::{Cartridge, Mirroring};
use crate::ppu::Ppu;

/// ROM in windows of 8 KB for the CPU and of 1 KB for the PPU. Banks are counted
/// in the size of the window they are put in, negative ones from the end, and
/// they wrap at the end of the memory.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Banks {
    #[serde(skip)]
    pub prg_rom: Vec<u8>,
    #[serde(skip)]
    pub chr_rom: Vec<u8>,
    /// The program is in flash memory that the board lets it write to
    #[serde(default)]
    pub flash: Option<Flash>,
    /// Pattern memory that the PPU can write to
    #[serde(with = "emu_core::serde_state::blob")]
    chr_ram: Vec<u8>,
    prg: [usize; 4],
    chr: [usize; 8],
    /// The windows of the PPU that show RAM, one bit each
    chr_ram_windows: u8,
    /// The pattern memory does not answer
    chr_off: bool,
    /// The program cannot write to the pattern RAM.
    #[serde(default)]
    chr_ram_locked: bool,
    /// The windows of the CPU where nothing answers, one bit each
    #[serde(default)]
    prg_off: u8,
    /// The size of the RAM at $6000, which is not here
    pub ram_size: usize,
    /// How the nametables are connected before the game changes it
    pub header_mirroring: Mirroring,
}

const PRG_WINDOW: usize = 0x2000;
const CHR_WINDOW: usize = 0x400;

/// `bank` of the size of `count` windows as the number of its first window
fn first_window(bank: i32, count: usize, memory: usize, window: usize) -> usize {
    let windows = (memory / window).max(1) as i32;
    (bank * count as i32).rem_euclid(windows) as usize
}

impl Banks {
    /// The first 32 KB, or what the board has instead, with the first 8 KB of
    /// pattern memory. Boards have `chr_ram` bytes of RAM if they lack ROM.
    pub fn new(cart: Cartridge, chr_ram: usize) -> Self {
        let no_chr_rom = cart.chr_rom.is_empty();
        Self {
            prg: std::array::from_fn(|i| first_window(i as i32, 1, cart.prg_rom.len(), PRG_WINDOW)),
            chr: std::array::from_fn(|i| i),
            chr_ram: vec![0; if no_chr_rom { chr_ram } else { 0 }],
            chr_ram_windows: if no_chr_rom { 0xFF } else { 0 },
            chr_off: false,
            chr_ram_locked: false,
            prg_off: 0,
            ram_size: cart.ram_size,
            header_mirroring: cart.mirroring,
            flash: (cart.mapper == 30 && cart.has_battery && !cart.prg_rom.is_empty())
                .then(|| Flash::new(&cart.prg_rom)),
            prg_rom: cart.prg_rom,
            chr_rom: cart.chr_rom,
        }
    }

    pub fn has_chr_ram(&self) -> bool {
        !self.chr_ram.is_empty()
    }

    /// Put a bank of 8, 16 or 32 KB at `address`
    pub fn set_prg(&mut self, address: u16, size_kb: usize, bank: i32) {
        let count = size_kb / 8;
        let first = first_window(bank, count, self.prg_rom.len(), PRG_WINDOW);
        let windows = (self.prg_rom.len() / PRG_WINDOW).max(1);
        let start = (address as usize - 0x8000) / PRG_WINDOW;
        for i in 0..count {
            self.prg[start + i] = (first + i) % windows;
            self.prg_off &= !(1 << (start + i));
        }
    }

    /// Choose a socket without a ROM for the windows from `address`
    pub fn remove_prg(&mut self, address: u16, size_kb: usize) {
        let start = (address as usize - 0x8000) / PRG_WINDOW;
        for window in start..start + size_kb / 8 {
            self.prg_off |= 1 << window;
        }
    }

    /// A write to the flash memory in the bank of 16 KB at $8000
    pub fn write_flash(&mut self, address: u16, value: u8) {
        let address = self.prg[0] * PRG_WINDOW + (address as usize & 0x3FFF);
        if let Some(flash) = &mut self.flash {
            flash.write(address, value, &mut self.prg_rom);
        }
    }

    pub fn read_prg(&self, address: u16) -> u8 {
        if self.prg_off & (1 << ((address as usize - 0x8000) / PRG_WINDOW)) != 0 {
            // The bus still has the upper half of the address, as the CPU has just read it.
            return (address >> 8) as u8;
        }
        self.prg_byte(self.prg_bank(address), address)
    }

    /// A byte of an 8 KB bank
    pub fn prg_byte(&self, bank: usize, address: u16) -> u8 {
        let windows = (self.prg_rom.len() / PRG_WINDOW).max(1);
        let index = bank % windows * PRG_WINDOW + address as usize % PRG_WINDOW;
        self.prg_rom.get(index).copied().unwrap_or(0)
    }

    /// A byte of the pattern ROM
    pub fn chr_byte(&self, index: usize) -> u8 {
        let size = self.chr_rom.len().max(1);
        self.chr_rom.get(index % size).copied().unwrap_or(0)
    }

    /// A bank of 1 KB of the pattern ROM. It is empty if there is no ROM.
    pub fn chr_bank(&self, bank: usize) -> &[u8] {
        let count = (self.chr_rom.len() / CHR_WINDOW).max(1);
        let start = bank % count * CHR_WINDOW;
        self.chr_rom.get(start..start + CHR_WINDOW).unwrap_or(&[])
    }

    /// The 8 KB bank at `address`
    pub fn prg_bank(&self, address: u16) -> usize {
        self.prg[(address as usize - 0x8000) / PRG_WINDOW]
    }

    /// Turn the pattern memory on or off
    pub fn set_chr_on(&mut self, ppu: &mut Ppu, on: bool) {
        self.chr_off = !on;
        self.show_chr(ppu);
    }

    /// Let the program write to the pattern RAM, or not
    pub fn set_chr_writable(&mut self, ppu: &mut Ppu, on: bool) {
        self.chr_ram_locked = !on;
        self.show_chr(ppu);
    }

    /// Put a bank of 1, 2, 4 or 8 KB at `address` of the PPU
    pub fn set_chr(&mut self, ppu: &mut Ppu, address: usize, size_kb: usize, bank: i32) {
        self.set_chr_windows(ppu, address, size_kb, bank, self.chr_rom.is_empty());
    }

    fn set_chr_windows(
        &mut self,
        ppu: &mut Ppu,
        address: usize,
        size_kb: usize,
        bank: i32,
        ram: bool,
    ) {
        self.store_chr_ram(ppu);
        let memory = if ram { &self.chr_ram } else { &self.chr_rom }.len();
        let first = first_window(bank, size_kb, memory, CHR_WINDOW);
        for i in 0..size_kb {
            let window = address / CHR_WINDOW + i;
            self.chr[window] = (first + i) % (memory / CHR_WINDOW).max(1);
            self.chr_ram_windows &= !(1 << window);
            self.chr_ram_windows |= (ram as u8) << window;
        }
        self.show_chr(ppu);
    }

    /// The bank of pattern RAM that a window shows
    fn chr_ram_bank(&self, window: usize) -> Option<usize> {
        (self.chr_ram_windows & (1 << window) != 0).then_some(self.chr[window])
    }

    /// Copy what the game wrote to pattern RAM back from the PPU, which works on
    /// a copy
    pub fn store_chr_ram(&mut self, ppu: &Ppu) {
        for (window, shown) in ppu
            .chr
            .as_chunks::<CHR_WINDOW>()
            .0
            .iter()
            .take(8)
            .enumerate()
        {
            if let Some(bank) = self.chr_ram_bank(window) {
                let start = bank * CHR_WINDOW;
                if let Some(bank) = self.chr_ram.get_mut(start..start + CHR_WINDOW) {
                    bank.copy_from_slice(shown);
                }
            }
        }
    }

    /// Give the PPU the selected banks
    pub fn show_chr(&self, ppu: &mut Ppu) {
        ppu.chr.resize(8 * CHR_WINDOW, 0);
        for (window, shown) in ppu
            .chr
            .as_chunks_mut::<CHR_WINDOW>()
            .0
            .iter_mut()
            .enumerate()
        {
            let is_ram = self.chr_ram_windows & (1 << window) != 0;
            let memory = if is_ram { &self.chr_ram } else { &self.chr_rom };
            let start = self.chr[window] * CHR_WINDOW;
            match memory.get(start..start + CHR_WINDOW) {
                _ if self.chr_off => shown.fill(0xFF),
                Some(bank) => shown.copy_from_slice(bank),
                None => shown.fill(0),
            }
        }
        ppu.set_chr_ram_banks(std::array::from_fn(|window| {
            self.chr_ram_bank(window).filter(|_| !self.chr_ram_locked)
        }));
    }
}
