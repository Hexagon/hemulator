//! Atari 5200 debugger: disassembly, memory and chip state.

use crate::Atari5200System;
use emu_core::atari8::antic::VBLANK_LINE;
use emu_core::atari8::machine;
use emu_core::debug::{CpuState, Debugger, DisassembledInstruction, MemoryRegion};
use emu_core::disasm_6502;

/// Chip state for the debug panel
#[derive(Debug, Clone)]
pub struct DebugInfo {
    pub cartridge: Option<CartridgeInfo>,
    pub scanline: u16,
    pub cycle: u8,
    pub in_vblank: bool,
    pub display_list: u16,
    pub display_list_instruction: u8,
    pub dma_control: u8,
    /// COLPM0-3, COLPF0-3, COLBK
    pub colors: [u8; 9],
    pub priority: u8,
    /// Players 0-3, missiles 0-3
    pub positions: [u8; 8],
}

#[derive(Debug, Clone)]
pub struct CartridgeInfo {
    pub size: usize,
    pub mapper: &'static str,
    pub banks: Vec<u8>,
}

impl Atari5200System {
    /// Get debug information
    pub fn debug_info(&self) -> DebugInfo {
        let h = self.cpu.memory.hardware();
        DebugInfo {
            cartridge: h.board.cartridge.as_ref().map(|c| CartridgeInfo {
                size: c.size(),
                mapper: c.mapper().name(),
                banks: c.banks().to_vec(),
            }),
            scanline: h.chips.antic.scanline(),
            cycle: h.chips.antic.cycle(),
            in_vblank: h.chips.antic.scanline() >= VBLANK_LINE || h.chips.antic.in_vblank(),
            display_list: h.chips.antic.display_list(),
            display_list_instruction: h.chips.antic.instruction(),
            dma_control: h.chips.antic.dma_control(),
            colors: *h.chips.gtia.colors(),
            priority: h.chips.gtia.priority(),
            positions: h.chips.gtia.positions(),
        }
    }

    pub(crate) fn trace_instruction(&mut self) {
        if let Some(instruction) = self.disassemble_instruction(self.cpu.pc as u32) {
            let state = self.get_cpu_state();
            self.instruction_tracer.trace(instruction, state);
        }
    }
}

impl Debugger for Atari5200System {
    fn disassemble_instruction(&self, address: u32) -> Option<DisassembledInstruction> {
        let memory = self.read_memory(address, 3)?;
        disasm_6502::disassemble_6502(&memory, address)
    }

    fn read_memory(&self, address: u32, length: usize) -> Option<Vec<u8>> {
        self.cpu.memory.hardware().read_memory(address, length)
    }

    fn get_memory_regions(&self) -> Vec<MemoryRegion> {
        [
            ("RAM", 0x0000, 0x3FFF, "16 KB RAM", true),
            ("Cartridge", 0x4000, 0xBFFF, "Cartridge ROM", false),
            ("GTIA", 0xC000, 0xC01F, "Color, player, collision", true),
            ("ANTIC", 0xD400, 0xD40F, "Display list and DMA", true),
            ("POKEY", 0xE800, 0xE80F, "Sound, timers, input", true),
            ("BIOS", 0xF800, 0xFFFF, "Font and 5200 OS", false),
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
