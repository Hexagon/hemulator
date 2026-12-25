//! Debugger: disassembly, memory and registers

use crate::Atari800System;
use emu_core::atari8::machine;
use emu_core::debug::{CpuState, Debugger, DisassembledInstruction, MemoryRegion};
use emu_core::disasm_6502;

impl Atari800System {
    pub(crate) fn trace_instruction(&mut self) {
        if let Some(instruction) = self.disassemble_instruction(self.cpu.pc as u32) {
            let state = self.get_cpu_state();
            self.instruction_tracer.trace(instruction, state);
        }
    }
}

impl Debugger for Atari800System {
    fn disassemble_instruction(&self, address: u32) -> Option<DisassembledInstruction> {
        let memory = self.read_memory(address, 3)?;
        disasm_6502::disassemble_6502(&memory, address)
    }

    fn read_memory(&self, address: u32, length: usize) -> Option<Vec<u8>> {
        self.cpu.memory.hardware().read_memory(address, length)
    }

    fn get_memory_regions(&self) -> Vec<MemoryRegion> {
        [
            ("RAM", 0x0000, 0x7FFF, "RAM", true),
            ("Cartridge", 0x8000, 0xBFFF, "Cartridge, BASIC or RAM", true),
            ("GTIA", 0xD000, 0xD01F, "Color, player, collision", true),
            ("POKEY", 0xD200, 0xD20F, "Sound, timers, input", true),
            ("PIA", 0xD300, 0xD303, "Joysticks, memory control", true),
            ("ANTIC", 0xD400, 0xD40F, "Display list and DMA", true),
            ("OS", 0xD800, 0xFFFF, "Operating system or RAM", true),
        ]
        .into_iter()
        .map(|(name, start, end, text, writable)| {
            MemoryRegion::new(name, start, end, text, true, writable)
        })
        .collect()
    }

    fn get_cpu_state(&self) -> CpuState {
        machine::cpu_state(&self.cpu)
    }

    emu_core::impl_debugger_execution_history!();
}
