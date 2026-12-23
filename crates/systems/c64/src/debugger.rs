//! Commodore 64 debugger: disassembly, memory and chip state.

use crate::C64System;
use emu_core::cpu_6502::Memory6502;
use emu_core::debug::{CpuRegister, CpuState, Debugger, DisassembledInstruction, MemoryRegion};
use emu_core::disasm_6502;

/// Chip state for the debug panel
#[derive(Debug, Clone)]
pub struct DebugInfo {
    pub model: &'static str,
    pub raster: u16,
    pub cycle: u8,
    /// $D000-$D03F as the CPU reads them
    pub vic: [u8; 64],
    /// $D400-$D41F as last written
    pub sid: [u8; 32],
}

impl C64System {
    /// Get debug information
    pub fn debug_info(&self) -> DebugInfo {
        let h = self.cpu.memory.hardware();
        DebugInfo {
            model: self.model.name(),
            raster: h.vic.raster(),
            cycle: h.vic.line_cycle(),
            vic: h.vic.registers(),
            sid: h.sid.registers(),
        }
    }

    pub(crate) fn trace_instruction(&mut self) {
        if let Some(instruction) = self.disassemble_instruction(self.cpu.pc as u32) {
            let state = self.get_cpu_state();
            self.instruction_tracer.trace(instruction, state);
        }
    }
}

impl Debugger for C64System {
    fn disassemble_instruction(&self, address: u32) -> Option<DisassembledInstruction> {
        let memory = self.read_memory(address, 3)?;
        disasm_6502::disassemble_6502(&memory, address)
    }

    fn read_memory(&self, address: u32, length: usize) -> Option<Vec<u8>> {
        if address > 0xFFFF {
            return None;
        }
        let end = (address as usize + length).min(0x10000);
        Some(
            (address as usize..end)
                .map(|a| self.cpu.memory.peek(a as u16))
                .collect(),
        )
    }

    fn get_memory_regions(&self) -> Vec<MemoryRegion> {
        [
            ("Zero Page", 0x0000, 0x00FF, "Processor port, zero page"),
            ("Stack", 0x0100, 0x01FF, "CPU stack"),
            ("RAM", 0x0200, 0x9FFF, "RAM, or cartridge at $8000"),
            ("BASIC", 0xA000, 0xBFFF, "BASIC ROM, cartridge or RAM"),
            ("High RAM", 0xC000, 0xCFFF, "RAM"),
            ("I/O", 0xD000, 0xDFFF, "VIC, SID, color RAM, CIAs"),
            ("KERNAL", 0xE000, 0xFFFF, "KERNAL ROM, cartridge or RAM"),
        ]
        .into_iter()
        .map(|(name, start, end, text)| MemoryRegion::new(name, start, end, text, true, true))
        .collect()
    }

    fn get_cpu_state(&self) -> CpuState {
        let cpu = &self.cpu;
        let mut state = CpuState::new(cpu.pc as u32);
        state.add_register(CpuRegister::new_16bit("PC", cpu.pc));
        for (name, value) in [("A", cpu.a), ("X", cpu.x), ("Y", cpu.y), ("SP", cpu.sp)] {
            state.add_register(CpuRegister::new_8bit(name, value));
        }
        for (name, bit) in [
            ("N", 7),
            ("V", 6),
            ("B", 4),
            ("D", 3),
            ("I", 2),
            ("Z", 1),
            ("C", 0),
        ] {
            state.add_flag(name, cpu.status >> bit & 1 != 0);
        }
        state
    }

    emu_core::impl_debugger_execution_history!();
}
