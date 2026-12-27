//! Debugger support.

use emu_core::debug::{CpuRegister, CpuState, Debugger, DisassembledInstruction, MemoryRegion};

use crate::GameAndWatchSystem;

/// Address of the RAM in the debugger's memory view.
pub(crate) const RAM_BASE: u32 = 0x1000;
/// Address of the melody ROM in the debugger's memory view.
const MELODY_BASE: u32 = 0x2000;

impl Debugger for GameAndWatchSystem {
    fn disassemble_instruction(&self, address: u32) -> Option<DisassembledInstruction> {
        let address16 = u16::try_from(address).ok()?;
        if usize::from(address16) >= self.cpu.model().program_size() {
            return None;
        }
        // The program counter is a shift register, so an argument is not at
        // the next address. Report the opcode alone to list every address.
        let (text, mut bytes) = self.cpu.disassemble(address16);
        bytes.truncate(1);
        Some(DisassembledInstruction::new(address, bytes, text))
    }

    fn read_memory(&self, address: u32, length: usize) -> Option<Vec<u8>> {
        let byte = |address: u32| {
            let (memory, base) = match address {
                MELODY_BASE.. => (self.cpu.melody_rom(), MELODY_BASE),
                RAM_BASE.. => (self.cpu.ram(), RAM_BASE),
                _ => (self.cpu.rom(), 0),
            };
            memory.get((address - base) as usize).copied().unwrap_or(0)
        };
        Some(
            (0..length as u32)
                .map(|i| byte(address.wrapping_add(i)))
                .collect(),
        )
    }

    fn get_memory_regions(&self) -> Vec<MemoryRegion> {
        let mut regions = vec![
            MemoryRegion::new(
                "ROM",
                0,
                self.cpu.model().program_size() as u32 - 1,
                "Program ROM",
                true,
                false,
            ),
            MemoryRegion::new(
                "RAM",
                RAM_BASE,
                RAM_BASE + self.cpu.ram().len() as u32 - 1,
                "Work and display RAM (one nibble per address)",
                true,
                true,
            ),
        ];
        if self.cpu.model().has_melody_rom() {
            regions.push(MemoryRegion::new(
                "Melody",
                MELODY_BASE,
                MELODY_BASE + 0xFF,
                "Melody ROM",
                true,
                false,
            ));
        }
        regions
    }

    fn get_cpu_state(&self) -> CpuState {
        let mut state = CpuState::new(u32::from(self.cpu.pc()));
        for register in self.cpu.registers() {
            state.add_register(CpuRegister::new(
                register.name,
                u32::from(register.value),
                register.bits,
            ));
        }
        for (name, set) in self.cpu.flags() {
            state.add_flag(name, set);
        }
        state
    }
}
