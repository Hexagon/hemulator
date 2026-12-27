//! Debugger for both CPUs.
//!
//! Each CPU has its own breakpoints and history. The view of registers, memory
//! and instructions is about one of them: the one that
//! [`NdsSystem::select_processor`] chose, or that a breakpoint stopped.

use crate::arm9::{DTCM_SIZE, ITCM_SIZE};
use crate::{io, run_cpu, NdsSystem, MAIN_RAM_SIZE};
use emu_core::breakpoints::BreakpointManager;
use emu_core::cpu_arm7tdmi::{Arm7Tdmi, MemoryArm7};
use emu_core::debug::{CpuRegister, CpuState, Debugger, DisassembledInstruction, MemoryRegion};
use emu_core::disasm_arm7tdmi::{disassemble_arm, disassemble_thumb};
use emu_core::instruction_tracer::InstructionTracer;

/// Names of the CPUs, at [`io::ARM9`] and [`io::ARM7`]
pub const PROCESSORS: [&str; 2] = ["ARM9", "ARM7"];

/// What the debugger keeps for each CPU
#[derive(Debug, Default)]
pub(crate) struct CpuDebug {
    pub breakpoints: BreakpointManager,
    pub tracer: InstructionTracer,
}

impl CpuDebug {
    /// Whether it has to look at each instruction
    pub fn is_active(&self) -> bool {
        self.breakpoints.is_armed() || self.tracer.is_enabled()
    }

    /// Run `cpu` to `end` in its cycles. `halt_requested` tells whether it halts
    /// before its next instruction, and `peek` reads its memory. Returns false at
    /// a breakpoint.
    fn run<M: MemoryArm7>(
        &mut self,
        cpu: &mut Arm7Tdmi<M>,
        end: u64,
        halt_requested: impl Fn(&M) -> bool,
        peek: impl Fn(&M, u32) -> u8,
    ) -> bool {
        while cpu.get_state().cycles < end {
            // A halted CPU does not execute the instruction until it wakes up
            let waits = halt_requested(&cpu.memory) || cpu.halted && !cpu.memory.halt_irq_pending();
            if !waits {
                if self.breakpoints.stops_at(cpu.pc()) {
                    return false;
                }
                if self.tracer.is_enabled() {
                    let peek = |addr| peek(&cpu.memory, addr);
                    let instruction = disassemble(cpu.pc(), cpu.is_thumb(), peek);
                    self.tracer.trace(instruction, cpu_state(cpu));
                }
            }
            if self.breakpoints.watches_data() && !cpu.is_software_interrupt_next() {
                cpu.watched(&mut self.breakpoints, |cpu| cpu.step());
            } else {
                // One cycle is enough for one instruction
                run_cpu(cpu, cpu.get_state().cycles + 1);
            }
        }
        true
    }
}

fn disassemble(address: u32, thumb: bool, peek: impl Fn(u32) -> u8) -> DisassembledInstruction {
    let bytes = |count: u32| (0..count).map(|i| peek(address.wrapping_add(i))).collect();
    let (bytes, mnemonic): (Vec<u8>, _) = if thumb {
        let bytes: Vec<u8> = bytes(2);
        let opcode = u16::from_le_bytes([bytes[0], bytes[1]]);
        (bytes, disassemble_thumb(opcode, address))
    } else {
        let bytes: Vec<u8> = bytes(4);
        let opcode = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        (bytes, disassemble_arm(opcode, address))
    };
    DisassembledInstruction::new(address, bytes, mnemonic)
}

fn cpu_state<M: MemoryArm7>(cpu: &Arm7Tdmi<M>) -> CpuState {
    let mut state = CpuState::new(cpu.pc());
    state.add_register(CpuRegister::new_32bit("PC", cpu.pc()));
    for (i, &value) in cpu.gpr[..13].iter().enumerate() {
        state.add_register(CpuRegister::new_32bit(format!("R{i}"), value));
    }
    for (name, value) in [("SP", cpu.gpr[13]), ("LR", cpu.gpr[14]), ("CPSR", cpu.cpsr)] {
        state.add_register(CpuRegister::new_32bit(name, value));
    }
    for (name, bit) in [
        ("N", 31),
        ("Z", 30),
        ("C", 29),
        ("V", 28),
        ("Q", 27),
        ("I", 7),
        ("F", 6),
        ("T", 5),
    ] {
        state.add_flag(name, cpu.cpsr & 1 << bit != 0);
    }
    state.add_flag(format!("Mode={:?}", cpu.current_mode()), true);
    state.add_flag("Halted", cpu.halted);
    state
}

impl NdsSystem {
    pub(crate) fn run_arm9_debugged(&mut self, end: u64) -> bool {
        let halts = |bus: &crate::Arm9Bus| bus.halt_request;
        self.debug[io::ARM9].run(&mut self.arm9, end, halts, |bus, addr| bus.peek(addr))
    }

    /// Main RAM has to be lent to the ARM7.
    pub(crate) fn run_arm7_debugged(&mut self, end: u64) -> bool {
        let halts = |bus: &crate::Arm7Bus| bus.halt_request;
        let peek = |bus: &crate::Arm7Bus, addr| bus.peek(addr, &bus.shared);
        self.debug[io::ARM7].run(&mut self.arm7, end, halts, peek)
    }

    /// Choose the CPU that the debugger shows: [`io::ARM9`] or [`io::ARM7`]
    pub fn select_processor(&mut self, cpu: usize) {
        if cpu < PROCESSORS.len() {
            self.shown_cpu = cpu;
        }
    }

    /// The breakpoints of a CPU, [`io::ARM9`] or [`io::ARM7`]
    pub fn get_breakpoint_manager(&self, cpu: usize) -> &BreakpointManager {
        &self.debug[cpu].breakpoints
    }

    /// The breakpoints of a CPU, to change them
    pub fn breakpoint_manager_mut(&mut self, cpu: usize) -> &mut BreakpointManager {
        &mut self.debug[cpu].breakpoints
    }

    /// The history of the CPU that the debugger shows
    pub fn get_instruction_tracer(&self) -> &InstructionTracer {
        &self.debug[self.shown_cpu].tracer
    }

    /// The histories of both CPUs
    pub fn instruction_tracers_mut(&mut self) -> [&mut InstructionTracer; 2] {
        self.debug.each_mut().map(|debug| &mut debug.tracer)
    }
}

impl Debugger for NdsSystem {
    fn processors(&self) -> &'static [&'static str] {
        &PROCESSORS
    }

    fn processor(&self) -> usize {
        self.shown_cpu
    }

    fn disassemble_instruction(&self, address: u32) -> Option<DisassembledInstruction> {
        let thumb = if self.shown_cpu == io::ARM9 {
            self.arm9.is_thumb()
        } else {
            self.arm7.is_thumb()
        };
        Some(disassemble(address, thumb, |addr| self.peek(addr)))
    }

    fn read_memory(&self, address: u32, length: usize) -> Option<Vec<u8>> {
        let addresses = (0..length).map(|i| address.wrapping_add(i as u32));
        Some(addresses.map(|addr| self.peek(addr)).collect())
    }

    fn get_memory_regions(&self) -> Vec<MemoryRegion> {
        let region = |name, start: u32, size: usize, description, writable| {
            let end = start + (size as u32 - 1);
            MemoryRegion::new(name, start, end, description, true, writable)
        };
        let main = region("Main RAM", 0x0200_0000, MAIN_RAM_SIZE, "4 MB, shared", true);
        if self.shown_cpu == io::ARM7 {
            return vec![
                main,
                region(
                    "WRAM",
                    0x0380_0000,
                    0x1_0000,
                    "64 KB, only the ARM7's",
                    true,
                ),
                region(
                    "Shared WRAM",
                    0x0300_0000,
                    0x8000,
                    "The ARM7's part, or its own WRAM if it has none",
                    true,
                ),
                region("I/O", 0x0400_0000, 0x600, "Registers of the ARM7", true),
                region("BIOS", 0, 0x4000, "Replacement of the BIOS", false),
            ];
        }
        let dtcm = self.arm9.memory.dtcm_region() & 0xFFFF_F000;
        vec![
            main,
            region("ITCM", 0, ITCM_SIZE, "32 KB for code, in the CPU", true),
            region("DTCM", dtcm, DTCM_SIZE, "16 KB for data, in the CPU", true),
            region(
                "Shared WRAM",
                0x0300_0000,
                0x8000,
                "The ARM9's part; the DTCM can cover it",
                true,
            ),
            region("I/O", 0x0400_0000, 0x2000, "Registers of the ARM9", true),
            region("Palettes", 0x0500_0000, 0x800, "Engine A, then B", true),
            region("VRAM BG A", 0x0600_0000, 0x8_0000, "Backgrounds", true),
            region("VRAM BG B", 0x0620_0000, 0x2_0000, "Backgrounds", true),
            region("VRAM OBJ A", 0x0640_0000, 0x4_0000, "Sprites", true),
            region("VRAM OBJ B", 0x0660_0000, 0x2_0000, "Sprites", true),
            region("VRAM LCDC", 0x0680_0000, 0xA_4000, "Banks A to I", true),
            region("OAM", 0x0700_0000, 0x800, "Engine A, then B", true),
            region(
                "BIOS",
                0xFFFF_0000,
                0x1000,
                "Replacement of the BIOS",
                false,
            ),
        ]
    }

    fn get_cpu_state(&self) -> CpuState {
        if self.shown_cpu == io::ARM9 {
            cpu_state(&self.arm9)
        } else {
            cpu_state(&self.arm7)
        }
    }

    fn get_execution_history(&self) -> Vec<emu_core::debug::ExecutionTrace> {
        self.get_instruction_tracer().get_history()
    }

    fn has_execution_history(&self) -> bool {
        self.get_instruction_tracer().is_enabled()
    }
}

impl NdsSystem {
    /// A byte as the shown CPU sees it, without side effects
    fn peek(&self, addr: u32) -> u8 {
        if self.shown_cpu == io::ARM9 {
            self.arm9.memory.peek(addr)
        } else {
            self.arm7.memory.peek(addr, &self.arm9.memory.shared)
        }
    }
}
