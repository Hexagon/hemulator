//! SA-1 (Super Accelerator 1): a second 65C816 on the cartridge
//!
//! The chip has its own 65C816 at 10.74 MHz, 2 KB of internal RAM (I-RAM), a
//! memory controller for ROM and battery RAM (BW-RAM), DMA with conversion of
//! bitmaps to SNES tiles, an arithmetic unit, a reader of bit streams and a
//! timer. Both CPUs reach all memories at the same time.
//!
//! - [`memory`]: what each CPU sees, and the registers
//! - [`dma`]: copies and character conversion
//!
//! The chip catches up with the SNES CPU after each of its instructions.
//!
//! ## References
//!
//! - <https://problemkaputt.de/fullsnes.htm#snescartsa1programmable10mhz65c816cpuakasuperaccelerator35games>
//! - <https://wiki.superfamicom.org/sa-1-registers>
//! - <https://sneslab.net/wiki/SA-1>
//! - ares (`ares/sfc/coprocessor/sa1`), for timing and details

mod dma;
mod memory;
#[cfg(test)]
mod tests;

use crate::coprocessors::{ChipType, EnhancementChip};
use emu_core::cpu_65c816::{Cpu65c816, Registers65c816};
use memory::{Interrupt, Sa1Memory};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Cycles of the master clock in one cycle of the SA-1's CPU
const CLOCKS_PER_CYCLE: u32 = 2;

pub struct Sa1 {
    cpu: Cpu65c816<Sa1Memory>,
    /// Master clock cycles the chip is behind the SNES CPU. Negative when its
    /// last instruction went past it.
    behind: i64,
}

#[derive(Serialize)]
struct SavedRef<'a> {
    cpu: Registers65c816,
    behind: i64,
    memory: &'a Sa1Memory,
}

#[derive(Deserialize)]
struct Saved {
    cpu: Registers65c816,
    behind: i64,
    memory: Sa1Memory,
}

impl Sa1 {
    /// `bw_ram_size` must be a power of two. `lines_per_frame` is that of the
    /// console, which the timer follows.
    pub fn new(rom: Vec<u8>, bw_ram_size: usize, lines_per_frame: u32) -> Self {
        let memory = Sa1Memory::new(rom, bw_ram_size, lines_per_frame);
        Self {
            cpu: Cpu65c816::new(memory),
            behind: 0,
        }
    }

    /// Run one instruction, or take an interrupt. Returns master clock cycles.
    fn step(&mut self) -> u32 {
        let start = self.cpu.cycles;
        if let Some(interrupt) = self.cpu.memory.take_interrupt() {
            self.cpu.memory.begin_vector(interrupt);
            if interrupt == Interrupt::Nmi {
                self.cpu.trigger_nmi();
            } else {
                // Ends WAI, but does nothing more while the CPU has interrupts off
                self.cpu.trigger_irq();
            }
            self.cpu.memory.end_vector();
        }
        self.cpu.step();
        let cycles = (self.cpu.cycles - start) as u32 + self.cpu.memory.take_wait_cycles();
        cycles * CLOCKS_PER_CYCLE
    }
}

impl EnhancementChip for Sa1 {
    fn board_ram(&self) -> Option<&[u8]> {
        Some(self.cpu.memory.bw_ram())
    }

    fn board_ram_mut(&mut self) -> Option<&mut [u8]> {
        Some(self.cpu.memory.bw_ram_mut())
    }

    fn read(&mut self, addr: u32) -> u8 {
        self.cpu.memory.snes_read(addr)
    }

    fn write(&mut self, addr: u32, value: u8) {
        let was_in_reset = self.cpu.memory.in_reset();
        self.cpu.memory.snes_write(addr, value);
        if was_in_reset && !self.cpu.memory.in_reset() {
            self.cpu.memory.begin_vector(Interrupt::Reset);
            self.cpu.reset();
            self.cpu.memory.end_vector();
        }
    }

    fn reset(&mut self) {
        self.cpu.memory.reset();
        self.behind = 0;
    }

    fn chip_type(&self) -> ChipType {
        ChipType::Sa1
    }

    fn save_state(&self) -> Result<Value, serde_json::Error> {
        serde_json::to_value(SavedRef {
            cpu: self.cpu.registers(),
            behind: self.behind,
            memory: &self.cpu.memory,
        })
    }

    fn load_state(&mut self, state: &Value) -> Result<(), String> {
        let saved = Saved::deserialize(state).map_err(|e| format!("SA-1 state: {e}"))?;
        self.cpu.memory.restore(saved.memory)?;
        self.cpu.set_registers(saved.cpu);
        self.behind = saved.behind;
        Ok(())
    }

    fn tick(&mut self, cycles: u64) {
        self.behind += cycles as i64;
        while self.behind > 0 {
            let clocks = if self.cpu.memory.is_halted() {
                self.behind as u32
            } else {
                self.step()
            };
            self.cpu.memory.advance_timer(clocks);
            self.behind -= i64::from(clocks);
        }
        self.cpu.memory.snes_instruction_done();
    }

    fn maps_address(&self, addr: u32) -> bool {
        memory::is_mapped_for_snes(addr)
    }

    fn irq_line(&self) -> bool {
        self.cpu.memory.snes_irq()
    }
}
