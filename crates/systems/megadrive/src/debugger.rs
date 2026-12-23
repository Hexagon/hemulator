//! Debugger of the Mega Drive

use crate::MegaDriveSystem;
use emu_core::cpu_68000::{CARRY, EXTEND, NEGATIVE, OVERFLOW, SUPERVISOR, TRACE, ZERO};
use emu_core::debug::{CpuRegister, CpuState, Debugger, DisassembledInstruction, MemoryRegion};
use emu_core::disasm_68000::disassemble_68000;

impl MegaDriveSystem {
    /// Read without side effects. Registers of chips give 0xFF.
    fn peek_word(&self, addr: u32) -> u16 {
        let hardware = self.hardware();
        match addr >> 16 & 0xFF {
            0xA0 => {
                let byte = |addr: u32| hardware.peek_z80(addr as u16 & 0x7FFF);
                u16::from_be_bytes([byte(addr), byte(addr + 1)])
            }
            _ => hardware.peek_word(addr & 0xFF_FFFE).unwrap_or(0xFFFF),
        }
    }
}

impl Debugger for MegaDriveSystem {
    fn disassemble_instruction(&self, address: u32) -> Option<DisassembledInstruction> {
        if address > 0xFF_FFFF || address & 1 != 0 {
            return None;
        }
        Some(disassemble_68000(
            &mut |addr| self.peek_word(addr & 0xFF_FFFF),
            address,
        ))
    }

    fn read_memory(&self, address: u32, length: usize) -> Option<Vec<u8>> {
        if address > 0xFF_FFFF {
            return None;
        }
        let end = (address as usize + length).min(0x100_0000) as u32;
        let read = |addr: u32| self.peek_word(addr & !1).to_be_bytes()[addr as usize & 1];
        Some((address..end).map(read).collect())
    }

    fn get_memory_regions(&self) -> Vec<MemoryRegion> {
        let region = MemoryRegion::new;
        vec![
            region("ROM", 0x00_0000, 0x3F_FFFF, "Cartridge", true, false),
            region("Z80", 0xA0_0000, 0xA0_FFFF, "Memory of the Z80", true, true),
            region("I/O", 0xA1_0000, 0xA1_001F, "Pads, version", true, true),
            region(
                "Z80 control",
                0xA1_1100,
                0xA1_1201,
                "Bus and reset",
                true,
                true,
            ),
            region(
                "VDP",
                0xC0_0000,
                0xC0_001F,
                "Video chip and PSG",
                true,
                true,
            ),
            region("RAM", 0xFF_0000, 0xFF_FFFF, "Work RAM", true, true),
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
        let z80 = &self.cpu.bus.z80;
        state.add_register(CpuRegister::new_16bit("Z80 PC", z80.pc));
        state.add_register(CpuRegister::new_16bit("Z80 SP", z80.sp));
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
