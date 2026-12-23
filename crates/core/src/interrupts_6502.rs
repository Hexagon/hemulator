//! Interrupt inputs of the 6502 family for systems that run the machine from
//! the CPU's bus accesses (see [`Memory6502::CYCLE_EXACT`]).
//!
//! The bus reports the state of both lines once for every CPU cycle. An
//! instruction then looks at the state in its next to last cycle, which gives
//! the real chip's behaviour:
//!
//! - a line that changes in the last cycle waits for one more instruction
//! - CLI, SEI and PLP change the I flag after it has been looked at, unless
//!   RDY holds up the last cycle of CLI or SEI
//! - a taken branch within a page looks one cycle earlier
//! - an NMI in the first four cycles of a BRK or IRQ sequence takes it over
//! - the first instruction of a handler always runs

use crate::cpu_6502::{Cpu6502, Memory6502};
use serde::{Deserialize, Serialize};

/// State of the NMI and IRQ inputs
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterruptInputs {
    /// Level of the NMI line, to find its edges
    nmi_line: bool,
    /// An NMI edge waits for the CPU
    nmi_pending: bool,
    /// Lines in the last CPU cycles, newest in bit 0
    nmi_history: u8,
    irq_history: u8,
    /// RDY holds up the CPU. The value is the IRQ line before that.
    stalled: Option<bool>,
    /// The same for a stall right before the last cycle
    last_stall: Option<bool>,
    /// Cycle within a BRK or interrupt sequence
    sequence: Option<u8>,
    /// An NMI took over the current sequence
    hijacked: bool,
}

impl InterruptInputs {
    /// A cycle in which the CPU ran. `true` means that the line is asserted.
    #[inline]
    pub fn cycle(&mut self, nmi: bool, irq: bool) {
        self.sample_nmi(nmi);
        self.nmi_history = self.nmi_history << 1 | self.nmi_pending as u8;
        self.irq_history = self.irq_history << 1 | irq as u8;
        self.last_stall = self.stalled.take();
        if let Some(n) = &mut self.sequence {
            *n += 1;
        }
    }

    /// A cycle in which RDY held up the CPU. The inputs are still sampled.
    #[inline]
    pub fn stalled_cycle(&mut self, nmi: bool, irq: bool) {
        self.stalled.get_or_insert(self.irq_history & 1 != 0);
        self.sample_nmi(nmi);
        self.nmi_history |= self.nmi_pending as u8;
        self.irq_history = self.irq_history & !1 | irq as u8;
    }

    #[inline]
    fn sample_nmi(&mut self, nmi: bool) {
        self.nmi_pending |= nmi && !self.nmi_line;
        self.nmi_line = nmi;
    }

    /// Address that a vector fetch really uses. Call it for every read of
    /// $FFFE/$FFFF, before the cycle runs.
    pub fn vector_address(&mut self, addr: u16) -> u16 {
        // The vector is chosen one cycle before it is fetched
        let nmi = self.nmi_history & 2 != 0;
        if addr == 0xFFFE && self.sequence == Some(5) && nmi && self.nmi_pending {
            self.nmi_pending = false;
            self.hijacked = true;
        }
        if self.hijacked && self.sequence.is_some() && addr >= 0xFFFE {
            addr - 4
        } else {
            addr
        }
    }

    fn begin_sequence(&mut self) {
        self.sequence = Some(0);
        self.hijacked = false;
    }

    fn end_sequence(&mut self) {
        self.sequence = None;
        self.hijacked = false;
        self.nmi_history = 0;
        self.irq_history = 0;
    }
}

/// A cycle exact bus with interrupt inputs
pub trait InterruptBus: Memory6502 {
    fn interrupt_inputs(&mut self) -> &mut InterruptInputs;
}

impl<M: InterruptBus> Cpu6502<M> {
    /// Execute one instruction, and the interrupt sequence that follows it if
    /// there is one. Returns the CPU cycles used.
    pub fn step_with_interrupts(&mut self) -> u32 {
        const BRK: u8 = 0x00;
        const CLI: u8 = 0x58;
        const SEI: u8 = 0x78;
        const PLP: u8 = 0x28;
        const IRQ_DISABLE: u8 = 0x04;

        let status_before = self.status;
        let op = self.memory.peek(self.pc);
        if op == BRK {
            self.memory.interrupt_inputs().begin_sequence();
            let cycles = self.step();
            self.memory.interrupt_inputs().end_sequence();
            return cycles;
        }
        let cycles = self.step();
        if self.jammed {
            return cycles;
        }

        let taken_branch = op & 0x1F == 0x10 && cycles == 3;
        let masked = self.status & IRQ_DISABLE != 0;
        let was_masked = status_before & IRQ_DISABLE != 0;
        let inputs = self.memory.interrupt_inputs();
        let ago = 1 + taken_branch as u8;
        let nmi = inputs.nmi_history >> ago & 1 != 0;
        let irq = inputs.irq_history >> ago & 1 != 0;
        let irq = match (op, inputs.last_stall) {
            // The flag changes while RDY holds up the last cycle, and the
            // CPU keeps looking
            (CLI | SEI, Some(irq_before)) => irq_before && !was_masked || irq && !masked,
            (CLI | SEI | PLP, _) => irq && !was_masked,
            _ => irq && !masked,
        };
        if nmi {
            inputs.nmi_pending = false;
            inputs.begin_sequence();
            self.trigger_nmi();
        } else if irq {
            inputs.begin_sequence();
            self.trigger_irq_unmasked();
        } else {
            return cycles;
        }
        self.memory.interrupt_inputs().end_sequence();
        cycles + 7
    }
}
