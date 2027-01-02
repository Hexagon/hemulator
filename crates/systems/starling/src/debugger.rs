//! Debugger of the Starling-16

use crate::bus::{RAM_SIZE, RAM_START};
use crate::StarlingSystem;
use emu_core::cpu_68000::{CARRY, EXTEND, NEGATIVE, OVERFLOW, SUPERVISOR, TRACE, ZERO};
use emu_core::debug::{CpuRegister, CpuState, Debugger, DisassembledInstruction, MemoryRegion};
use emu_core::disasm_68000::disassemble_68000;

impl Debugger for StarlingSystem {
    fn disassemble_instruction(&self, address: u32) -> Option<DisassembledInstruction> {
        if address > 0xFF_FFFF || address & 1 != 0 {
            return None;
        }
        let mut read = |addr: u32| self.cpu.bus.peek(addr & 0xFF_FFFF);
        Some(disassemble_68000(&mut read, address))
    }

    fn read_memory(&self, address: u32, length: usize) -> Option<Vec<u8>> {
        if address > 0xFF_FFFF {
            return None;
        }
        let end = (address as usize + length).min(0x100_0000) as u32;
        let read = |addr: u32| self.cpu.bus.peek(addr & !1).to_be_bytes()[addr as usize & 1];
        Some((address..end).map(read).collect())
    }

    fn get_memory_regions(&self) -> Vec<MemoryRegion> {
        let region = MemoryRegion::new;
        let ram_end = RAM_START + RAM_SIZE as u32 - 1;
        vec![
            region("ROM", 0x00_0000, 0x3F_FFFF, "Game", true, false),
            region("Video", 0x80_0000, 0x80_001F, "Two HuC6270", true, true),
            region("Priority", 0x80_0020, 0x80_002F, "HuC6202", true, true),
            region("Colors", 0x80_0040, 0x80_004F, "HuC6260", true, true),
            region("Sound", 0x80_0060, 0x80_007F, "PSG", false, true),
            region("Pads", 0x80_0080, 0x80_0087, "Buttons", true, false),
            region("EEPROM", 0x80_0090, 0x80_0091, "Lines", true, true),
            region("GSU RAM", 0x61_0000, 0x61_FFFF, "Super FX", true, true),
            region("RAM", RAM_START, ram_end, "Work RAM", true, true),
        ]
    }

    fn get_cpu_state(&self) -> CpuState {
        let regs = &self.cpu.regs;
        let pc = regs.instruction_address();
        let mut state = CpuState::new(pc);
        state.add_register(CpuRegister::new_32bit("PC", pc));
        for (name, values) in [("D", regs.d), ("A", regs.a)] {
            for (n, val) in values.into_iter().enumerate() {
                state.add_register(CpuRegister::new_32bit(format!("{name}{n}"), val));
            }
        }
        state.add_register(CpuRegister::new_16bit("SR", regs.sr));
        state.add_register(CpuRegister::new_32bit("USP", regs.usp()));
        state.add_register(CpuRegister::new_32bit("SSP", regs.ssp()));
        for (name, flag) in [
            ("C", CARRY),
            ("V", OVERFLOW),
            ("Z", ZERO),
            ("N", NEGATIVE),
            ("X", EXTEND),
            ("S", SUPERVISOR),
            ("T", TRACE),
        ] {
            state.add_flag(name, regs.sr & flag != 0);
        }
        state
    }

    emu_core::impl_debugger_execution_history!();
}
