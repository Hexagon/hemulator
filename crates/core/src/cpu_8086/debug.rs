//! Debug exceptions (#DB): single step and the breakpoints of the 80386
//!
//! - The trap flag TF raises #DB after an instruction, except after one that
//!   loads SS and after INT, whose handler runs at full speed
//! - DR0-DR3 hold linear addresses. DR7 enables each of them for execution
//!   (before the instruction), writes or accesses to data (after it)
//! - DR6 tells the handler what happened
//! - The resume flag RF skips breakpoints on execution for one instruction
//! - With the general detect flag GD, an access to a debug register raises #DB,
//!   and the handler starts with the flag clear
//!
//! Not implemented: breakpoints on I/O ports of the Pentium (CR4.DE), and the T
//! bit of a TSS.
//!
//! References: Intel 80386 Programmer's Reference Manual, chapter 12; Intel 64
//! and IA-32 Architectures Software Developer's Manual, volume 3, "Debug
//! Registers".

use super::pmode::{IntSource, SEG_CS};
use super::{Cpu8086, Memory8086, FLAG_TF};
use crate::breakpoints::{Breakpoint, BreakpointManager};
use crate::data_watch::DataAccess;

/// DR6: #DB because of TF
pub(crate) const DR6_SINGLE_STEP: u32 = 1 << 14;
/// DR6: #DB because of [`DR7_GENERAL_DETECT`]
const DR6_GENERAL_DETECT: u32 = 1 << 13;
const DR7_GENERAL_DETECT: u32 = 1 << 13;
const FLAG_RF: u32 = 1 << 16;

/// What a breakpoint waits for (the R/W field of DR7)
const ON_EXECUTION: u32 = 0;
const ON_WRITE: u32 = 1;
const ON_ACCESS: u32 = 3;

/// Breakpoints on data that the user of the emulator has set. The program does
/// not know of them.
#[derive(Debug)]
pub(super) struct Watch {
    breakpoints: BreakpointManager,
    hit: Option<Breakpoint>,
}

impl<M: Memory8086> Cpu8086<M> {
    /// Compare the operands of the instructions in [`Cpu8086::step`] with the
    /// breakpoints on data, if there are any. Their addresses are linear.
    /// [`Cpu8086::run`] does not look at them.
    pub fn watch(&mut self, breakpoints: &BreakpointManager) {
        self.watch = breakpoints.watches_data().then(|| {
            Box::new(Watch {
                breakpoints: breakpoints.clone(),
                hit: None,
            })
        });
    }

    /// The first breakpoint on data that was hit since the last call
    pub fn take_watch_hit(&mut self) -> Option<Breakpoint> {
        self.watch.as_mut()?.hit.take()
    }

    /// Whether [`Self::check_data_breakpoints`] wants to know of accesses
    #[inline]
    pub(super) fn is_data_watched(&self) -> bool {
        self.debug_regs[7] & 0xFF != 0 || self.watch.is_some()
    }

    /// Whether each instruction has to be looked at for debug exceptions
    #[inline]
    pub(crate) fn is_debugging(&self) -> bool {
        self.flags & (FLAG_TF | FLAG_RF) != 0 || self.debug_regs[7] & 0xFF != 0
    }

    /// The rest of [`Cpu8086::step`] when debug exceptions are possible
    #[cold]
    pub(crate) fn step_debugging(&mut self) -> u32 {
        let resume = self.flags & FLAG_RF;
        if resume == 0 {
            let at = self.linear(SEG_CS, self.ip);
            let hit = self.matching_breakpoints(at, |kind| kind == ON_EXECUTION);
            if hit != 0 {
                self.segment_override = None;
                self.debug_regs[6] |= hit;
                self.deliver_debug_exception();
                return 1;
            }
        }
        self.flags &= !FLAG_RF;
        self.debug_trap = if self.flags & FLAG_TF != 0 {
            DR6_SINGLE_STEP
        } else {
            0
        };

        let cycles = self.step_inner();
        self.segment_override = None;
        self.check_next_ip();
        let trap = std::mem::take(&mut self.debug_trap);
        if self.pending_fault.is_some() {
            // The instruction starts again after the fault
            self.flags |= resume;
            self.fault_snapshot[7] |= resume;
            self.deliver_pending_fault();
        } else if trap != 0 {
            self.debug_regs[6] |= trap;
            self.deliver_debug_exception();
        }
        cycles
    }

    /// Raise #DB for an access to a debug register if DR7 asks for it
    pub(crate) fn is_debug_register_guarded(&mut self) -> bool {
        let is_guarded = self.debug_regs[7] & DR7_GENERAL_DETECT != 0;
        if is_guarded {
            self.debug_regs[7] &= !DR7_GENERAL_DETECT;
            self.debug_regs[6] |= DR6_GENERAL_DETECT;
            self.raise(1, None);
        }
        is_guarded
    }

    /// What a program reads from a debug register. The Pentium has fixed values
    /// for the reserved bits of DR6 and DR7.
    pub(crate) fn debug_register(&self, idx: u8) -> u32 {
        let value = self.debug_regs[idx as usize];
        match idx {
            6 if self.model.supports_pentium_instructions() => value & 0xE00F | 0xFFFF_0FF0,
            7 if self.model.supports_pentium_instructions() => value & 0xFFFF_23FF | 0x400,
            _ => value,
        }
    }

    fn deliver_debug_exception(&mut self) {
        self.halted = false;
        self.halted_by_hlt = false;
        self.deliver_interrupt(1, None, IntSource::Exception);
        if let Some(fault) = self.pending_fault.take() {
            self.deliver_interrupt(fault.vector, fault.error, IntSource::Exception);
            if self.pending_fault.take().is_some() {
                self.shutdown = true;
            }
        }
    }

    /// Note breakpoints on data at the linear address `at`
    #[cold]
    pub(crate) fn check_data_breakpoints(&mut self, at: u32, is_write: bool) {
        self.debug_trap |= self.matching_breakpoints(at, |kind| {
            kind == ON_ACCESS || (is_write && kind == ON_WRITE)
        });
        if let Some(watch) = self.watch.as_mut().filter(|watch| watch.hit.is_none()) {
            let access = DataAccess {
                address: at,
                size: 1,
                mask: u32::MAX,
                is_write,
            };
            watch.hit = access.find(&watch.breakpoints);
        }
    }

    /// The bits of DR6 for the enabled breakpoints that cover the address `at`
    fn matching_breakpoints(&self, at: u32, is_wanted: impl Fn(u32) -> bool) -> u32 {
        let control = self.debug_regs[7];
        (0..4)
            .filter(|n| control >> (2 * n) & 3 != 0)
            .filter(|n| {
                let field = control >> (16 + 4 * n);
                // Length 1, 2 or 4, at a multiple of it
                let mask = !(field >> 2 & 3);
                is_wanted(field & 3) && (self.debug_regs[*n as usize] ^ at) & mask == 0
            })
            .fold(0, |bits, n| bits | 1 << n)
    }

    /// Whether the instruction at IP, after a LOCK prefix, may have one: it
    /// has to change memory, and be of the kinds that Intel lists
    pub(crate) fn is_lock_allowed(&mut self) -> bool {
        let start = self.ip;
        let is_allowed = self.decode_lockable();
        self.ip = start;
        is_allowed
    }

    fn decode_lockable(&mut self) -> bool {
        let mut opcode = self.fetch_u8();
        while matches!(
            opcode,
            0x26 | 0x2E | 0x36 | 0x3E | 0x64..=0x67 | 0xF0 | 0xF2 | 0xF3
        ) {
            opcode = self.fetch_u8();
        }
        let is_0f = opcode == 0x0F;
        if is_0f {
            opcode = self.fetch_u8();
        }
        let has_modrm = if is_0f {
            // BTS, BTR, BTC, group 8, CMPXCHG, XADD, CMPXCHG8B
            matches!(
                opcode,
                0xAB | 0xB3 | 0xBB | 0xBA | 0xB0 | 0xB1 | 0xC0 | 0xC1 | 0xC7
            )
        } else {
            // ADD to XOR with a memory destination, groups 1 and 3, XCHG,
            // INC and DEC
            (opcode < 0x38 && opcode & 7 < 2)
                || matches!(
                    opcode,
                    0x80..=0x83 | 0x86 | 0x87 | 0xF6 | 0xF7 | 0xFE | 0xFF
                )
        };
        if !has_modrm {
            return false;
        }
        let (modbits, op, _) = Self::decode_modrm(self.fetch_u8());
        modbits != 0b11
            && match (is_0f, opcode) {
                (true, 0xBA) => op >= 5,                    // BTS, BTR, BTC
                (true, 0xC7) => op == 1,                    // CMPXCHG8B
                (false, 0x80..=0x83) => op != 7,            // Not CMP
                (false, 0xF6 | 0xF7) => op == 2 || op == 3, // NOT, NEG
                (false, 0xFE | 0xFF) => op < 2,             // INC, DEC
                _ => true,
            }
    }
}
