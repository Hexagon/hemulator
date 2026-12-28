//! NES CPU wrapper around the reusable 6502 core

use crate::bus::Bus;
use emu_core::breakpoints::BreakpointManager;
use emu_core::cpu_6502::{Cpu6502, Memory6502, Registers6502};
use emu_core::data_watch::Watched;

/// NES-specific memory implementation that uses NES bus or fallback array
#[derive(Debug)]
pub enum NesMemory {
    /// Simple array-based memory for testing
    Array(Box<[u8; 0x10000]>),
    /// NES bus with PPU, APU, mappers, etc.
    Bus(Box<crate::bus::NesBus>),
}

impl NesMemory {
    pub fn new_array() -> Self {
        Self::Array(Box::new([0; 0x10000]))
    }

    pub fn new_bus(bus: crate::bus::NesBus) -> Self {
        Self::Bus(Box::new(bus))
    }

    pub fn bus(&self) -> Option<&crate::bus::NesBus> {
        match self {
            Self::Bus(b) => Some(b),
            _ => None,
        }
    }

    pub fn bus_mut(&mut self) -> Option<&mut crate::bus::NesBus> {
        match self {
            Self::Bus(b) => Some(b),
            _ => None,
        }
    }
}

impl Memory6502 for NesMemory {
    fn read(&self, addr: u16) -> u8 {
        match self {
            Self::Array(mem) => mem[addr as usize],
            Self::Bus(bus) => bus.read(addr),
        }
    }

    fn write(&mut self, addr: u16, val: u8) {
        match self {
            Self::Array(mem) => mem[addr as usize] = val,
            Self::Bus(bus) => bus.write(addr, val),
        }
    }

    const DUMMY_READS: bool = true;
    const DUMMY_WRITES: bool = true;
    const CYCLE_EXACT: bool = true;

    fn read_was_delayed(&self) -> bool {
        self.bus().is_some_and(|bus| bus.read_was_delayed())
    }

    fn peek(&self, addr: u16) -> u8 {
        match self {
            Self::Array(mem) => mem[addr as usize],
            Self::Bus(bus) => bus.peek(addr),
        }
    }
}

/// NES CPU - wrapper around the reusable 6502 core
#[derive(Debug)]
pub struct NesCpu {
    cpu: Cpu6502<NesMemory>,
}

impl NesCpu {
    pub fn new() -> Self {
        let mem = NesMemory::new_array();
        Self {
            cpu: Cpu6502::new(mem),
        }
    }

    pub fn reset(&mut self) {
        self.cpu.reset();
        self.run_copier_code();
    }

    /// The reset button, see [`Cpu6502::press_reset`]
    pub fn press_reset(&mut self) {
        self.cpu.press_reset();
        self.run_copier_code();
    }

    /// Set the NES bus (PPU, APU, mappers, etc.)
    pub fn set_bus(&mut self, bus: crate::bus::NesBus) {
        // Replace memory while preserving CPU state
        let mem = NesMemory::new_bus(bus);
        // Take ownership of cpu, swap memory, put it back
        let old_cpu = std::mem::replace(&mut self.cpu, Cpu6502::new(NesMemory::new_array()));
        self.cpu = old_cpu.with_memory(mem);
    }

    /// Get reference to bus if available
    pub fn bus(&self) -> Option<&crate::bus::NesBus> {
        self.cpu.memory.bus()
    }

    /// Get mutable reference to bus if available
    pub fn bus_mut(&mut self) -> Option<&mut crate::bus::NesBus> {
        self.cpu.memory.bus_mut()
    }

    /// Execute one instruction
    pub fn step(&mut self) -> u32 {
        self.cpu.step()
    }

    /// Let the CPU `run` with a look at the breakpoints on data, see
    /// [`emu_core::data_watch`].
    pub fn watched<R>(
        &mut self,
        breakpoints: &mut BreakpointManager,
        run: impl FnOnce(&mut Cpu6502<Watched<'_, NesMemory>>) -> R,
    ) -> R {
        self.cpu.watched(breakpoints, run)
    }

    /// Trigger NMI
    pub fn trigger_nmi(&mut self) {
        self.cpu.trigger_nmi();
    }

    /// Trigger IRQ without checking the I flag (caller already polled it).
    pub fn trigger_irq_unmasked(&mut self) {
        self.cpu.trigger_irq_unmasked();
    }

    // Public accessors for CPU state (used by NES system)
    pub fn a(&self) -> u8 {
        self.cpu.a
    }
    pub fn x(&self) -> u8 {
        self.cpu.x
    }
    pub fn y(&self) -> u8 {
        self.cpu.y
    }
    pub fn sp(&self) -> u8 {
        self.cpu.sp
    }
    pub fn status(&self) -> u8 {
        self.cpu.status
    }
    pub fn pc(&self) -> u16 {
        self.cpu.pc
    }
    pub fn cycles(&self) -> u64 {
        self.cpu.cycles
    }

    /// Registers for a save state
    pub fn registers(&self) -> Registers6502 {
        self.cpu.registers()
    }

    /// Continue with the registers and cycle count of a save state
    pub fn restore(&mut self, registers: Registers6502, cycles: u64) {
        self.cpu.set_registers(registers);
        self.cpu.cycles = cycles;
    }

    // Mutable accessors (used by NES system for initialization)
    pub fn set_pc(&mut self, pc: u16) {
        self.cpu.pc = pc;
    }

    /// Run the code of a copier before the game (see [`crate::bus::NesBus::copier_start`]).
    pub fn run_copier_code(&mut self) {
        let Some(start) = self.bus().and_then(|bus| bus.copier_start()) else {
            return;
        };
        let [low, high] = self.cpu.pc.wrapping_sub(1).to_le_bytes();
        for byte in [high, low] {
            self.cpu.memory.write(0x100 | self.cpu.sp as u16, byte);
            self.cpu.sp = self.cpu.sp.wrapping_sub(1);
        }
        self.cpu.pc = start;
    }
}

impl Default for NesCpu {
    fn default() -> Self {
        Self::new()
    }
}
