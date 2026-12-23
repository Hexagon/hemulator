//! Atari 7800 debugger: disassembly, memory and chip state.

use crate::cartridge::Board;
use crate::Atari7800System;
use emu_core::cpu_6502::Memory6502;
use emu_core::debug::{CpuRegister, CpuState, Debugger, DisassembledInstruction, MemoryRegion};
use emu_core::disasm_6502;

/// Chip state for the debug panel
#[derive(Debug, Clone)]
pub struct DebugInfo {
    pub cartridge: Option<CartridgeInfo>,
    pub standard: &'static str,
    pub scanline: u16,
    pub clock: u16,
    pub in_vblank: bool,
    pub maria_enabled: bool,
    pub control: u8,
    /// Display list list, its current entry and the display list
    pub lists: [u16; 3],
    pub colors: [u8; 32],
}

#[derive(Debug, Clone)]
pub struct CartridgeInfo {
    pub size: usize,
    pub ram_size: usize,
    pub board: Board,
    pub bank: usize,
    pub pokey: Option<u16>,
}

impl Atari7800System {
    /// Get debug information
    pub fn debug_info(&self) -> DebugInfo {
        let h = self.cpu.memory.hardware();
        DebugInfo {
            cartridge: h.memory.cartridge.as_ref().map(|c| CartridgeInfo {
                size: c.size(),
                ram_size: c.ram_size(),
                board: c.board(),
                bank: c.bank(),
                pokey: c.pokey(),
            }),
            standard: h.maria.standard().name(),
            scanline: h.maria.line(),
            clock: h.maria.clock(),
            in_vblank: h.maria.in_vblank(),
            maria_enabled: h.maria_enabled(),
            control: h.maria.control(),
            lists: h.maria.list_addresses(),
            colors: *h.maria.colors(),
        }
    }

    pub(crate) fn trace_instruction(&mut self) {
        if let Some(instruction) = self.disassemble_instruction(self.cpu.pc as u32) {
            let state = self.get_cpu_state();
            self.instruction_tracer.trace(instruction, state);
        }
    }
}

impl Debugger for Atari7800System {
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
            ("TIA", 0x0000, 0x001F, "Sound and buttons", true),
            ("MARIA", 0x0020, 0x003F, "Video", true),
            ("Zero page", 0x0040, 0x00FF, "RAM at $2040", true),
            ("Stack", 0x0140, 0x01FF, "RAM at $2140", true),
            ("RIOT", 0x0280, 0x0297, "Ports and timer", true),
            ("RIOT RAM", 0x0480, 0x04FF, "128 bytes RAM", true),
            ("RAM", 0x1800, 0x27FF, "4 KB RAM", true),
            ("Cartridge", 0x4000, 0xFFFF, "Cartridge or BIOS", false),
        ]
        .into_iter()
        .map(|(name, start, end, text, writable)| {
            MemoryRegion::new(name, start, end, text, true, writable)
        })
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
