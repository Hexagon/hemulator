//! PC Engine debugger: disassembly, memory and chip state.

use crate::bus::{Model, Region};
use crate::{CdMemory, PcEngineSystem};
use emu_core::cpu_huc6280::{flag, BusHuc6280};
use emu_core::debug::{CpuRegister, CpuState, Debugger, DisassembledInstruction, MemoryRegion};
use emu_core::disasm_huc6280::disassemble_huc6280;
use emu_core::huc6270::Phase;

/// Chip state for the debug panel
#[derive(Debug, Clone)]
pub struct DebugInfo {
    pub model: Model,
    pub region: Region,
    pub card_size: Option<usize>,
    pub card_ram: usize,
    /// Line of the television picture
    pub scanline: u16,
    pub vce_control: u8,
    pub vdcs: Vec<VdcInfo>,
}

/// State of a video controller
#[derive(Debug, Clone)]
pub struct VdcInfo {
    pub line: u16,
    pub phase: Phase,
    pub status: u8,
    pub registers: Vec<u16>,
}

impl PcEngineSystem {
    /// Get debug information
    pub fn debug_info(&self) -> DebugInfo {
        let hardware = self.hardware();
        let card = hardware.card.as_ref();
        DebugInfo {
            model: hardware.model,
            region: hardware.region,
            card_size: card.map(|card| card.size()),
            card_ram: card.map_or(0, |card| card.ram().len()),
            scanline: hardware.vce.line(),
            vce_control: hardware.vce.control(),
            vdcs: hardware
                .vdcs
                .iter()
                .map(|vdc| VdcInfo {
                    line: vdc.line(),
                    phase: vdc.vertical_phase(),
                    status: vdc.status(),
                    registers: vdc.registers().to_vec(),
                })
                .collect(),
        }
    }

    pub(crate) fn trace_instruction(&mut self) {
        if let Some(instruction) = self.disassemble_instruction(self.cpu.regs.pc as u32) {
            let state = self.get_cpu_state();
            self.instruction_tracer.trace(instruction, state);
        }
    }
}

/// Addresses are the ones the program uses, with 16 bits.
impl Debugger for PcEngineSystem {
    fn disassemble_instruction(&self, address: u32) -> Option<DisassembledInstruction> {
        let memory = self.read_memory(address, 7)?;
        disassemble_huc6280(&memory, address)
    }

    fn read_memory(&self, address: u32, length: usize) -> Option<Vec<u8>> {
        let start = u16::try_from(address).ok()? as usize;
        let end = (start + length).min(0x1_0000);
        let read = |at: usize| self.cpu.bus.peek(self.cpu.physical(at as u16));
        Some((start..end).map(read).collect())
    }

    fn get_memory_regions(&self) -> Vec<MemoryRegion> {
        let hardware = self.hardware();
        let memory = hardware.cd_memory.filter(|_| hardware.is_system_card);
        let has_arcade_card = memory == Some(CdMemory::ArcadeCard);
        let has_super_ram = memory.is_some_and(|memory| memory != CdMemory::CdRom);
        (0..8)
            .map(|n| {
                let page = self.cpu.regs.mpr[n as usize];
                let (text, writable) = match page {
                    0x40..=0x43 if has_arcade_card => ("Arcade Card", true),
                    0x68..=0x7F if has_super_ram => ("Super CD-ROM² RAM", true),
                    0..=0x7F if hardware.is_system_card => ("System Card", false),
                    0..=0x7F => ("HuCard", false),
                    0x80..=0x87 if hardware.cd.is_some() => ("CD-ROM² RAM", true),
                    0xF7 => ("Backup memory", true),
                    0xF8..=0xFB => ("RAM", true),
                    0xFF => ("Chips", true),
                    _ => ("Nothing", false),
                };
                let start = n * 0x2000;
                let name = format!("Page ${page:02X}");
                MemoryRegion::new(name, start, start + 0x1FFF, text, true, writable)
            })
            .collect()
    }

    fn get_cpu_state(&self) -> CpuState {
        let regs = &self.cpu.regs;
        let mut state = CpuState::new(regs.pc as u32);
        state.add_register(CpuRegister::new_16bit("PC", regs.pc));
        for (name, value) in [("A", regs.a), ("X", regs.x), ("Y", regs.y), ("SP", regs.sp)] {
            state.add_register(CpuRegister::new_8bit(name, value));
        }
        for (n, page) in regs.mpr.into_iter().enumerate() {
            state.add_register(CpuRegister::new_8bit(format!("MPR{n}"), page));
        }
        for (name, bit) in [
            ("N", flag::N),
            ("V", flag::V),
            ("T", flag::T),
            ("B", flag::B),
            ("D", flag::D),
            ("I", flag::I),
            ("Z", flag::Z),
            ("C", flag::C),
        ] {
            state.add_flag(name, regs.status & bit != 0);
        }
        state
    }

    emu_core::impl_debugger_execution_history!();
}
