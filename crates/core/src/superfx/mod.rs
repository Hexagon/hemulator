//! Super FX (GSU) graphics coprocessor.
//!
//! The GSU is a 16-bit RISC CPU on the game pak (Mario Chip 1, GSU-1, GSU-2)
//! used by Star Fox, Stunt Race FX, Vortex, Dirt Trax FX, Doom, Winter Gold
//! and Yoshi's Island. It renders into game pak RAM as SNES character data,
//! which the SNES CPU then DMAs to VRAM.
//!
//! The model is cycle-driven and follows the ares GSU core (ISC licence):
//!
//! - one-byte prefetch pipeline (the byte after a branch always executes)
//! - 512-byte instruction cache at CBR, also visible to the SNES at $3100
//! - ROM buffer (GETB/GETC via ROMBR:R14) and RAM write buffer with latency
//! - two 8-pixel plot caches converting PLOT to planar character data
//! - STOP raises an IRQ on the SNES CPU unless masked by CFGR
//! - while the GSU runs with RON set, the SNES CPU reads fixed interrupt
//!   vectors pointing into WRAM instead of ROM
//!
//! Time is counted in 21.47 MHz clocks (the SNES master clock): CLSR=0 runs
//! the GSU at half that rate. The GSU runs in slices after every SNES CPU
//! instruction.
//!
//! ## SNES memory map
//!
//! | Address                    | Contents                          |
//! |----------------------------|-----------------------------------|
//! | `00-3F,80-BF:3000-34FF`    | GSU registers and cache           |
//! | `00-3F,80-BF:6000-7FFF`    | first 8 KB of game pak RAM        |
//! | `00-3F,80-BF:8000-FFFF`    | ROM (LoROM layout)                |
//! | `40-5F,C0-DF:0000-FFFF`    | ROM (linear)                      |
//! | `70-71,F0-F1:0000-FFFF`    | game pak RAM                      |
//! | `78-79,F8-F9:0000-FFFF`    | backup RAM (only on some boards)  |
//!
//! ## References
//! - ares `component/processor/gsu` and `sfc/coprocessor/superfx`
//! - <https://problemkaputt.de/fullsnes.htm#snescartgsun>
//! - <https://snes.nesdev.org/wiki/Super_FX>

mod instructions;
mod memory;
mod pixel;
pub mod registers;
#[cfg(test)]
mod tests;

use registers::{sfr, Cfgr, PixelCache, Registers, Scmr};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cell::Cell;

/// GSU chip revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GsuRevision {
    /// Mario Chip 1 / GSU-1 (up to 1 MB ROM addressing in practice).
    Gsu1,
    /// GSU-2 (2 MB ROM, e.g. Yoshi's Island, Doom).
    Gsu2,
}

/// A decoded SNES-side address in the Super FX board's memory map.
enum Region {
    Io(u16),
    Rom(usize),
    Ram(usize),
    BackupRam(usize),
}

/// Super FX board: GSU core plus game pak ROM, RAM and optional backup RAM.
#[derive(Clone, Serialize, Deserialize)]
pub struct SuperFx {
    regs: Registers,
    #[serde(with = "crate::serde_state::big_array")]
    cache: [u8; 512],
    cache_valid: [bool; 32],
    pixelcache: [PixelCache; 2],
    /// Game pak ROM (not part of save states).
    #[serde(skip)]
    rom: Vec<u8>,
    #[serde(skip)]
    rom_mask: usize,
    /// Game pak RAM (frame buffer / work RAM, battery-backed on some games).
    #[serde(with = "crate::serde_state::blob")]
    ram: Vec<u8>,
    /// Backup RAM at $78-79 (empty when the board has none).
    #[serde(with = "crate::serde_state::blob")]
    bram: Vec<u8>,
    revision: GsuRevision,
    /// IRQ output to the SNES CPU (level, cleared by reading $3031).
    irq_line: bool,
    /// Clocks the GSU may still run (negative = ran ahead).
    budget: i64,
    /// Raised when the instruction in progress touched a bus that the SNES
    /// CPU currently owns (SCMR.RON/RAN clear).
    #[serde(skip)]
    bus_denied: Cell<bool>,
}

impl SuperFx {
    /// Create a Super FX board with `ram_size` bytes of game pak RAM
    /// (rounded up to a power of two).
    pub fn new(revision: GsuRevision, rom: Vec<u8>, ram_size: usize) -> Self {
        let ram_size = ram_size.max(1).next_power_of_two();
        let mut sfx = Self {
            regs: Registers::default(),
            cache: [0; 512],
            cache_valid: [false; 32],
            pixelcache: [PixelCache::default(); 2],
            rom_mask: rom.len().max(1).next_power_of_two() - 1,
            rom,
            ram: vec![0; ram_size],
            bram: Vec::new(),
            revision,
            irq_line: false,
            budget: 0,
            bus_denied: Cell::new(false),
        };
        sfx.power();
        sfx
    }

    /// Add backup RAM mapped at $78-79 (size rounded up to a power of two).
    pub fn set_backup_ram_size(&mut self, size: usize) {
        self.bram = if size == 0 {
            Vec::new()
        } else {
            vec![0; size.next_power_of_two()]
        };
    }

    /// Read private GSU RAM from another host. While the GSU owns the RAM bus,
    /// the host sees open bus. The SNES board retains its own existing behavior.
    pub fn host_ram_read(&self, offset: usize) -> u8 {
        if self.running() && self.regs.scmr.ran {
            0xFF
        } else {
            self.ram_byte(offset)
        }
    }

    /// The host cannot write private RAM while the GSU owns it.
    pub fn host_ram_write(&mut self, offset: usize, value: u8) {
        if !(self.running() && self.regs.scmr.ran) {
            let index = offset & (self.ram.len() - 1);
            self.ram[index] = value;
        }
    }

    /// Game pak RAM contents (for battery saves and debugging).
    pub fn ram(&self) -> &[u8] {
        &self.ram
    }

    /// Mutable game pak RAM (for loading battery saves).
    pub fn ram_mut(&mut self) -> &mut [u8] {
        &mut self.ram
    }

    /// GSU register file (debugging).
    pub fn registers(&self) -> &Registers {
        &self.regs
    }

    /// True while the GSU is executing (SFR.G).
    pub fn running(&self) -> bool {
        self.regs.flag(sfr::G)
    }

    fn power(&mut self) {
        self.regs = Registers {
            pipeline: 0x01, // NOP
            vcr: match self.revision {
                GsuRevision::Gsu1 => 0x01,
                GsuRevision::Gsu2 => 0x04,
            },
            ..Registers::default()
        };
        self.cache = [0; 512];
        self.cache_valid = [false; 32];
        for pc in &mut self.pixelcache {
            pc.offset = 0xFFFF;
            pc.bitpend = 0;
        }
        self.irq_line = false;
        self.budget = 0;
    }

    /// Run one GSU instruction. Returns false when the instruction needed a
    /// bus that the SNES CPU owns: the GSU is then left exactly as it was
    /// before the instruction, to retry once the bus is handed back.
    fn execute(&mut self) -> bool {
        // With both buses granted no access can be refused, so the state
        // only has to be kept for a rewind while one is withheld.
        let rewind = (!self.regs.scmr.ron || !self.regs.scmr.ran).then(|| {
            (
                self.regs.clone(),
                self.pixelcache,
                self.cache,
                self.cache_valid,
                self.irq_line,
            )
        });
        self.bus_denied.set(false);
        self.execute_instruction();
        if !self.bus_denied.get() {
            return true;
        }
        if let Some((regs, pixelcache, cache, cache_valid, irq_line)) = rewind {
            self.regs = regs;
            self.pixelcache = pixelcache;
            self.cache = cache;
            self.cache_valid = cache_valid;
            self.irq_line = irq_line;
        }
        false
    }

    fn execute_instruction(&mut self) {
        let opcode = self.peekpipe();
        self.instruction(opcode);
        if self.regs.r14_modified {
            self.regs.r14_modified = false;
            self.update_rom_buffer();
        }
        if self.regs.r15_modified {
            self.regs.r15_modified = false;
        } else {
            self.regs.r[15] = self.regs.r[15].wrapping_add(1);
        }
    }

    /// Run the GSU for `clocks` 21.47 MHz clocks.
    pub fn run(&mut self, clocks: u64) {
        self.budget += clocks as i64;
        while self.budget > 0 {
            if !self.regs.flag(sfr::G) {
                // Idle: let pending buffer transfers finish, then drop the
                // remaining time (an idle GSU cannot run ahead).
                let clocks = self.budget.min(u32::MAX as i64) as u32;
                self.step(clocks);
                self.budget = 0;
                break;
            }
            if !self.execute() {
                // Waiting for the bus: the time passes without progress
                self.budget = 0;
                break;
            }
        }
    }

    fn decode(&self, addr: u32) -> Option<Region> {
        let bank = (addr >> 16) as u8;
        let offset = addr as u16;
        if bank & 0x40 == 0 {
            // $00-3F / $80-BF
            return match offset {
                0x3000..=0x34FF => Some(Region::Io(offset)),
                0x6000..=0x7FFF => Some(Region::Ram((offset & 0x1FFF) as usize)),
                0x8000..=0xFFFF => Some(Region::Rom(
                    (((bank & 0x3F) as usize) << 15) | (offset & 0x7FFF) as usize,
                )),
                _ => None,
            };
        }
        match bank & 0x7F {
            0x40..=0x5F => Some(Region::Rom(
                (((bank & 0x1F) as usize) << 16) | offset as usize,
            )),
            0x70..=0x71 => Some(Region::Ram(
                (((bank & 0x01) as usize) << 16) | offset as usize,
            )),
            0x78..=0x79 if !self.bram.is_empty() => Some(Region::BackupRam(
                (((bank & 0x01) as usize) << 16) | offset as usize,
            )),
            _ => None,
        }
    }

    /// Host register read at the GSU register offset ($3000-$34FF).
    pub fn read_io(&mut self, addr: u16) -> u8 {
        let addr = 0x3000 | (addr & 0x3FF);
        match addr {
            0x3100..=0x32FF => self.read_cache(addr - 0x3100),
            0x3000..=0x301F => (self.regs.r[((addr >> 1) & 15) as usize] >> ((addr & 1) * 8)) as u8,
            0x3030 => (self.regs.sfr & sfr::MASK) as u8,
            0x3031 => {
                let value = ((self.regs.sfr & sfr::MASK) >> 8) as u8;
                self.regs.set_flag(sfr::IRQ, false);
                self.irq_line = false;
                value
            }
            0x3034 => self.regs.pbr,
            0x3036 => self.regs.rombr,
            0x303B => self.regs.vcr,
            0x303C => self.regs.rambr,
            0x303E => self.regs.cbr as u8,
            0x303F => (self.regs.cbr >> 8) as u8,
            _ => 0,
        }
    }

    /// Host register write at the GSU register offset ($3000-$34FF).
    pub fn write_io(&mut self, addr: u16, data: u8) {
        let addr = 0x3000 | (addr & 0x3FF);
        match addr {
            0x3100..=0x32FF => self.write_cache(addr - 0x3100, data),
            0x3000..=0x301F => {
                let n = ((addr >> 1) & 15) as usize;
                let value = if addr & 1 == 0 {
                    (self.regs.r[n] & 0xFF00) | data as u16
                } else {
                    ((data as u16) << 8) | (self.regs.r[n] & 0x00FF)
                };
                self.regs.set_r(n, value);
                if n == 14 {
                    self.update_rom_buffer();
                }
                if addr == 0x301F {
                    // Writing the high byte of R15 starts the GSU.
                    self.regs.set_flag(sfr::G, true);
                }
            }
            0x3030 => {
                let was_running = self.regs.flag(sfr::G);
                self.regs.sfr = (self.regs.sfr & 0xFF00) | data as u16;
                if was_running && !self.regs.flag(sfr::G) {
                    self.regs.cbr = 0;
                    self.flush_cache();
                }
            }
            0x3031 => self.regs.sfr = ((data as u16) << 8) | (self.regs.sfr & 0x00FF),
            0x3033 => self.regs.bramr = data & 0x01 != 0,
            0x3034 => {
                self.regs.pbr = data & 0x7F;
                self.flush_cache();
            }
            0x3037 => self.regs.cfgr = Cfgr::from_byte(data),
            0x3038 => self.regs.scbr = data,
            0x3039 => self.regs.clsr = data & 0x01 != 0,
            0x303A => self.regs.scmr = Scmr::from_byte(data),
            _ => {}
        }
    }
}

/// Interrupt vectors the SNES CPU sees while the GSU owns the ROM bus:
/// COP=$0104, NMI=$0108, IRQ=$010C (all others $0100), i.e. WRAM.
const CPU_ROM_VECTORS: [u8; 16] = [
    0x00, 0x01, 0x00, 0x01, 0x04, 0x01, 0x00, 0x01, 0x00, 0x01, 0x08, 0x01, 0x00, 0x01, 0x0C, 0x01,
];

impl SuperFx {
    pub fn board_ram(&self) -> Option<&[u8]> {
        Some(&self.ram)
    }

    pub fn board_ram_mut(&mut self) -> Option<&mut [u8]> {
        Some(&mut self.ram)
    }

    pub fn read(&mut self, addr: u32) -> u8 {
        let running = self.regs.flag(sfr::G);
        match self.decode(addr) {
            Some(Region::Io(offset)) => self.read_io(offset),
            Some(Region::Rom(offset)) => {
                if running && self.regs.scmr.ron {
                    CPU_ROM_VECTORS[(addr & 15) as usize]
                } else {
                    self.rom_byte(offset)
                }
            }
            Some(Region::Ram(offset)) => {
                if running && self.regs.scmr.ran {
                    0 // open bus
                } else {
                    self.ram_byte(offset)
                }
            }
            Some(Region::BackupRam(offset)) => self.bram[offset & (self.bram.len() - 1)],
            None => 0,
        }
    }

    pub fn write(&mut self, addr: u32, value: u8) {
        match self.decode(addr) {
            Some(Region::Io(offset)) => self.write_io(offset, value),
            Some(Region::Ram(offset)) => {
                if !self.ram.is_empty() {
                    let mask = self.ram.len() - 1;
                    self.ram[offset & mask] = value;
                }
            }
            Some(Region::BackupRam(offset)) => {
                if self.regs.bramr {
                    let mask = self.bram.len() - 1;
                    self.bram[offset & mask] = value;
                }
            }
            Some(Region::Rom(_)) | None => {}
        }
    }

    pub fn maps_address(&self, addr: u32) -> bool {
        self.decode(addr).is_some()
    }

    pub fn irq_line(&self) -> bool {
        self.irq_line
    }

    pub fn reset(&mut self) {
        self.power();
    }

    /// Physical chip revision.
    pub fn revision(&self) -> GsuRevision {
        self.revision
    }

    pub fn save_state(&self) -> Result<Value, serde_json::Error> {
        serde_json::to_value(self)
    }

    pub fn load_state(&mut self, state: &Value) -> Result<(), String> {
        let mut loaded: SuperFx = SuperFx::deserialize(state)
            .map_err(|e| format!("Failed to deserialize SuperFX state: {}", e))?;
        if loaded.ram.len() != self.ram.len()
            || loaded.bram.len() != self.bram.len()
            || loaded.revision != self.revision
        {
            return Err("SuperFX state does not match this cartridge".to_string());
        }
        loaded.rom = std::mem::take(&mut self.rom);
        loaded.rom_mask = self.rom_mask;
        *self = loaded;
        Ok(())
    }

    pub fn tick(&mut self, cycles: u64) {
        self.run(cycles);
    }
}
