//! Atari 2600 debugger: disassembly, memory and chip state.

use crate::Atari2600System;
use emu_core::cpu_6502::Memory6502;
use emu_core::debug::{CpuRegister, CpuState, Debugger, DisassembledInstruction, MemoryRegion};
use emu_core::disasm_6502;

/// Console state for the debug panel
#[derive(Debug, Clone)]
pub struct DebugInfo {
    pub cartridge: Option<CartridgeInfo>,
    pub standard: String,
    /// Lines per frame, and the current line and color clock
    pub scanlines: u32,
    pub scanline: u32,
    pub clock: u8,
    pub controllers: [&'static str; 2],
}

#[derive(Debug, Clone)]
pub struct CartridgeInfo {
    pub size: usize,
    pub scheme: String,
    pub bank: usize,
}

/// TIA state for the inspector
#[derive(Debug, Clone)]
pub struct InspectorData {
    pub pf0: u8,
    pub pf1: u8,
    pub pf2: u8,
    pub playfield_reflect: bool,
    pub playfield_score_mode: bool,
    pub playfield_priority: bool,
    pub grp0: u8,
    pub grp1: u8,
    pub player0_x: u8,
    pub player1_x: u8,
    pub player0_reflect: bool,
    pub player1_reflect: bool,
    pub nusiz0: u8,
    pub nusiz1: u8,
    pub enam0: bool,
    pub enam1: bool,
    pub missile0_x: u8,
    pub missile1_x: u8,
    pub enabl: bool,
    pub ball_x: u8,
    /// Width in pixels
    pub ball_size: u8,
    pub colubk: u8,
    pub colupf: u8,
    pub colup0: u8,
    pub colup1: u8,
    pub cxm0p: u8,
    pub cxm1p: u8,
    pub cxp0fb: u8,
    pub cxp1fb: u8,
    pub cxm0fb: u8,
    pub cxm1fb: u8,
    pub cxblpf: u8,
    pub cxppmm: u8,
    pub vblank: bool,
    pub vsync: bool,
    /// Colors of the television standard in use
    pub palette: &'static [u32; 128],
}

impl Atari2600System {
    /// Get debug information
    pub fn debug_info(&self) -> DebugInfo {
        let h = self.cpu.memory.hardware();
        DebugInfo {
            cartridge: h.cartridge.as_ref().map(|c| CartridgeInfo {
                size: c.size(),
                scheme: c.scheme().name(),
                bank: c.current_bank(),
            }),
            standard: format!("{:?}", h.television.standard()).to_uppercase(),
            scanlines: h.television.scanlines(),
            scanline: h.television.line(),
            clock: h.tia.clock(),
            controllers: [0, 1].map(|port| h.controller_kind(port).name()),
        }
    }

    /// Get inspector data for the GUI
    pub fn get_inspector_data(&self) -> InspectorData {
        let h = self.cpu.memory.hardware();
        let state = h.tia.inspect();
        let [p0, p1] = &h.tia.players;
        let [m0, m1] = &h.tia.missiles;
        let [pf0, pf1, pf2] = state.playfield;
        let [colup0, colup1, colupf, colubk] = state.colors;
        let [cxm0p, cxm1p, cxp0fb, cxp1fb, cxm0fb, cxm1fb, cxblpf, cxppmm] = state.collisions;
        InspectorData {
            pf0,
            pf1,
            pf2,
            playfield_reflect: state.ctrlpf & 1 != 0,
            playfield_score_mode: state.ctrlpf & 2 != 0,
            playfield_priority: state.ctrlpf & 4 != 0,
            grp0: p0.current_graphics(),
            grp1: p1.current_graphics(),
            player0_x: state.player_x[0],
            player1_x: state.player_x[1],
            player0_reflect: p0.reflect,
            player1_reflect: p1.reflect,
            nusiz0: p0.nusiz,
            nusiz1: p1.nusiz,
            enam0: m0.enabled,
            enam1: m1.enabled,
            missile0_x: state.missile_x[0],
            missile1_x: state.missile_x[1],
            enabl: h.tia.ball.enabled,
            ball_x: state.ball_x,
            ball_size: 1 << h.tia.ball.size,
            colubk,
            colupf,
            colup0,
            colup1,
            cxm0p,
            cxm1p,
            cxp0fb,
            cxp1fb,
            cxm0fb,
            cxm1fb,
            cxblpf,
            cxppmm,
            vblank: state.vblank,
            vsync: state.vsync,
            palette: crate::tia::palette(h.television.standard()),
        }
    }

    pub(crate) fn trace_instruction(&mut self) {
        if let Some(instruction) = self.disassemble_instruction(self.cpu.pc as u32) {
            let state = self.get_cpu_state();
            self.instruction_tracer.trace(instruction, state);
        }
    }
}

impl Debugger for Atari2600System {
    fn disassemble_instruction(&self, address: u32) -> Option<DisassembledInstruction> {
        let memory = self.read_memory(address, 3)?;
        disasm_6502::disassemble_6502(&memory, address)
    }

    /// The upper three address bits are ignored, like by the 6507.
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
            ("TIA", 0x0000, 0x003F, "Video, sound, inputs", true),
            ("RAM", 0x0080, 0x00FF, "128 bytes RAM", true),
            ("RIOT", 0x0280, 0x029F, "Ports and timer", true),
            ("Cartridge", 0xF000, 0xFFFF, "Cartridge window", false),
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
