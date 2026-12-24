//! Debugger: disassembly, memory and registers

use crate::bus::Device;
use crate::MsxSystem;
use emu_core::debug::{CpuRegister, CpuState, Debugger, DisassembledInstruction, MemoryRegion};
use emu_core::disasm_z80;

impl Debugger for MsxSystem {
    fn disassemble_instruction(&self, address: u32) -> Option<DisassembledInstruction> {
        // The longest instruction of the Z80 has 4 bytes
        let memory = self.read_memory(address, 4)?;
        disasm_z80::disassemble_z80(&memory, address)
    }

    fn read_memory(&self, address: u32, length: usize) -> Option<Vec<u8>> {
        let start = u16::try_from(address).ok()?;
        let addresses = (start..=0xFFFF).take(length);
        Some(addresses.map(|a| self.cpu.memory.peek(a)).collect())
    }

    fn get_memory_regions(&self) -> Vec<MemoryRegion> {
        let pages = self.cpu.memory.pages().into_iter().zip(0u32..);
        pages
            .map(|(device, page)| {
                let name = match device {
                    Device::Nothing => "Empty",
                    Device::MainRom => "BIOS",
                    Device::SubRom => "Sub ROM",
                    Device::Cartridge(0) => "Cartridge",
                    Device::Cartridge(_) => "Cartridge 2",
                    Device::Ram => "RAM",
                    Device::Disk => "Disk ROM",
                };
                let start = page * 0x4000;
                MemoryRegion::new(
                    name,
                    start,
                    start + 0x3FFF,
                    "What the slot registers select at the moment",
                    true,
                    device == Device::Ram,
                )
            })
            .collect()
    }

    fn get_cpu_state(&self) -> CpuState {
        let mut state = CpuState::new(self.cpu.pc as u32);

        // Add primary registers
        state.add_register(CpuRegister::new_16bit("PC", self.cpu.pc));
        state.add_register(CpuRegister::new_16bit("SP", self.cpu.sp));
        state.add_register(CpuRegister::new_8bit("A", self.cpu.a));
        state.add_register(CpuRegister::new_8bit("F", self.cpu.f));
        state.add_register(CpuRegister::new_8bit("B", self.cpu.b));
        state.add_register(CpuRegister::new_8bit("C", self.cpu.c));
        state.add_register(CpuRegister::new_8bit("D", self.cpu.d));
        state.add_register(CpuRegister::new_8bit("E", self.cpu.e));
        state.add_register(CpuRegister::new_8bit("H", self.cpu.h));
        state.add_register(CpuRegister::new_8bit("L", self.cpu.l));

        // Add shadow registers
        state.add_register(CpuRegister::new_8bit("A'", self.cpu.a_prime));
        state.add_register(CpuRegister::new_8bit("F'", self.cpu.f_prime));

        // Add index registers
        state.add_register(CpuRegister::new_16bit("IX", self.cpu.ix));
        state.add_register(CpuRegister::new_16bit("IY", self.cpu.iy));

        // Add special registers
        state.add_register(CpuRegister::new_8bit("I", self.cpu.i));
        state.add_register(CpuRegister::new_8bit("R", self.cpu.r));

        // Add flags (extracted from F register)
        // Z80 flags: S Z - H - P/V N C
        let flags = self.cpu.f;
        state.add_flag("S", (flags & 0x80) != 0); // Sign
        state.add_flag("Z", (flags & 0x40) != 0); // Zero
        state.add_flag("H", (flags & 0x10) != 0); // Half Carry
        state.add_flag("P/V", (flags & 0x04) != 0); // Parity/Overflow
        state.add_flag("N", (flags & 0x02) != 0); // Add/Subtract
        state.add_flag("C", (flags & 0x01) != 0); // Carry

        // Add interrupt state
        state.add_flag("IFF1", self.cpu.iff1);
        state.add_flag("IFF2", self.cpu.iff2);

        state
    }

    emu_core::impl_debugger_execution_history!();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Model;
    use emu_core::System;

    #[test]
    fn memory_and_registers() {
        let mut system = MsxSystem::new(Model::Msx);
        let regions = system.get_memory_regions();
        assert_eq!(regions.len(), 4);
        assert!(regions.iter().all(|r| r.name == "BIOS"));
        for _ in 0..60 {
            system.step_frame().unwrap();
        }
        assert_eq!(system.get_memory_regions()[3].name, "RAM");
        assert_eq!(system.read_memory(0xFFFE, 16).unwrap().len(), 2);
        assert!(system.read_memory(0x1_0000, 1).is_none());
        let state = system.get_cpu_state();
        assert!(state.registers.iter().any(|r| r.name == "IX"));
        assert_eq!(state.flags.flags.len(), 8);
        assert!(system.disassemble_instruction(0).is_some());
    }

    #[test]
    fn breakpoint_at_the_pc() {
        let mut system = MsxSystem::new(Model::Msx2);
        assert_eq!(system.check_breakpoint(), None);
        system.add_breakpoint(0);
        assert_eq!(system.check_breakpoint(), Some(0));
    }
}
