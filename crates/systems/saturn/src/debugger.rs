//! Debugger for the master CPU

use crate::SaturnSystem;
use emu_core::cpu_sh2::{SR_I, SR_M, SR_Q, SR_S, SR_T};
use emu_core::debug::{CpuRegister, CpuState, Debugger, DisassembledInstruction, MemoryRegion};
use emu_core::disasm_sh2::disassemble_sh2;

impl Debugger for SaturnSystem {
    fn disassemble_instruction(&self, address: u32) -> Option<DisassembledInstruction> {
        let opcode = [self.hw.peek(address), self.hw.peek(address.wrapping_add(1))];
        Some(disassemble_sh2(u16::from_be_bytes(opcode), address))
    }

    fn read_memory(&self, address: u32, length: usize) -> Option<Vec<u8>> {
        let addresses = (0..length).map(|i| address.wrapping_add(i as u32));
        Some(addresses.map(|addr| self.hw.peek(addr)).collect())
    }

    fn get_memory_regions(&self) -> Vec<MemoryRegion> {
        let region = |name, start: u32, size: u32, description, writable| {
            MemoryRegion::new(name, start, start + size - 1, description, true, writable)
        };
        vec![
            region(
                "Main RAM",
                0x0600_0000,
                0x10_0000,
                "1 MB, fast (WRAM-H)",
                true,
            ),
            region(
                "Low RAM",
                0x0020_0000,
                0x10_0000,
                "1 MB, slow (WRAM-L)",
                true,
            ),
            region("BIOS", 0, 0x8_0000, "BIOS ROM or its replacement", false),
            region(
                "Backup",
                0x0018_0000,
                0x1_0000,
                "32 KB on odd addresses",
                true,
            ),
            region(
                "Cartridge",
                0x0240_0000,
                0x40_0000,
                "4 MB RAM cartridge",
                true,
            ),
            region(
                "Sound RAM",
                0x05A0_0000,
                0x8_0000,
                "Shared with the 68000",
                true,
            ),
            region(
                "VDP1 VRAM",
                0x05C0_0000,
                0x8_0000,
                "Commands and textures",
                true,
            ),
            region("VDP2 VRAM", 0x05E0_0000, 0x8_0000, "Backgrounds", true),
            region("Colors", 0x05F0_0000, 0x1000, "Color RAM of the VDP2", true),
        ]
    }

    fn get_cpu_state(&self) -> CpuState {
        let cpu = &self.master;
        let mut state = CpuState::new(cpu.pc);
        state.add_register(CpuRegister::new_32bit("PC", cpu.pc));
        for (i, &val) in cpu.r.iter().enumerate() {
            state.add_register(CpuRegister::new_32bit(format!("R{i}"), val));
        }
        for (name, val) in [
            ("PR", cpu.pr),
            ("SR", cpu.sr),
            ("GBR", cpu.gbr),
            ("VBR", cpu.vbr),
            ("MACH", cpu.mach),
            ("MACL", cpu.macl),
        ] {
            state.add_register(CpuRegister::new_32bit(name, val));
        }
        for (name, mask) in [
            ("M", SR_M),
            ("Q", SR_Q),
            ("I", SR_I),
            ("S", SR_S),
            ("T", SR_T),
        ] {
            state.add_flag(name, cpu.sr & mask != 0);
        }
        state
    }

    emu_core::impl_debugger_execution_history!();
}
