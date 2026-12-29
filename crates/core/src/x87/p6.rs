//! What the P6 family added to the FPU: FCMOVcc, the comparisons that set
//! EFLAGS, and the state that FXSAVE stores.

use super::*;

/// What an instruction of the P6 family asks of the processor
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum P6Outcome {
    Done,
    /// The result of a comparison, for EFLAGS
    Flags {
        zf: bool,
        pf: bool,
        cf: bool,
    },
}

impl X87 {
    /// Whether a register form is one that came with the P6 family
    pub fn is_p6(opcode: u8, modrm: u8) -> bool {
        matches!(
            (opcode, modrm),
            (0xDA | 0xDB, 0xC0..=0xDF) | (0xDB | 0xDF, 0xE8..=0xF7)
        )
    }

    /// Execute one of the instructions of [`X87::is_p6`]. `condition` is that
    /// of FCMOVB, FCMOVE, FCMOVBE or FCMOVU; the opcode DBh negates it.
    pub fn execute_p6(&mut self, opcode: u8, modrm: u8, condition: bool) -> P6Outcome {
        let i = modrm & 7;
        if modrm < 0xE0 {
            self.move_if(i, condition != (opcode == 0xDB));
            return P6Outcome::Done;
        }
        let quiet = modrm < 0xF0;
        let (order, go_on) = if self.empty(0) || self.empty(i) {
            (None, self.stack_fault(false))
        } else {
            let mut ctx = self.ctx();
            let order = compare(&mut ctx, self.get(0), self.get(i), quiet);
            (order, self.finish(&ctx))
        };
        if !go_on {
            return P6Outcome::Done;
        }
        if opcode == 0xDF {
            self.pop();
        }
        P6Outcome::Flags {
            zf: matches!(order, Some(Ordering::Equal) | None),
            pf: order.is_none(),
            cf: matches!(order, Some(Ordering::Less) | None),
        }
    }

    /// FCMOVcc. An empty register is a stack fault even if nothing moves.
    fn move_if(&mut self, i: u8, moves: bool) {
        if self.empty(0) || self.empty(i) {
            if self.stack_fault(false) {
                self.set(0, F80::INDEFINITE);
            }
        } else if moves {
            let (to, from) = (self.physical(0), self.physical(i));
            self.regs[to] = self.regs[from];
            self.doubles[to] = self.doubles[from];
            self.is_double = self.is_double & !(1 << to) | (self.is_double >> from & 1) << to;
        }
    }

    /// FXSAVE: the state in the first 160 bytes, without MXCSR
    pub fn fxsave(&self, out: &mut [u8; 160]) {
        out[..2].copy_from_slice(&self.control.to_le_bytes());
        out[2..4].copy_from_slice(&self.status_word().to_le_bytes());
        // One bit for each physical register
        out[4] = self.used;
        out[6..8].copy_from_slice(&self.opcode.to_le_bytes());
        for (at, (segment, offset)) in [(8, self.code), (16, self.data)] {
            out[at..at + 4].copy_from_slice(&offset.to_le_bytes());
            out[at + 4..at + 6].copy_from_slice(&segment.to_le_bytes());
        }
        for i in 0..8 {
            let at = 32 + 16 * i;
            let v = self.get(i as u8);
            out[at..at + 8].copy_from_slice(&v.m.to_le_bytes());
            out[at + 8..at + 10].copy_from_slice(&v.se.to_le_bytes());
        }
    }

    /// FXRSTOR
    pub fn fxrstor(&mut self, data: &[u8; 160]) {
        let word = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
        let pointer = |at: usize| {
            let offset = u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
            (word(at + 4), offset)
        };
        self.control = word(0) | 0x40;
        let status = word(2);
        self.status = status & !0x3800;
        self.rounded = host::Rounded::NONE;
        self.top = (status >> 11 & 7) as u8;
        self.used = data[4];
        self.opcode = word(6) & 0x7FF;
        (self.code, self.data) = (pointer(8), pointer(16));
        for i in 0..8 {
            let at = 32 + 16 * i;
            let m = u64::from_le_bytes(data[at..at + 8].try_into().expect("8 bytes"));
            let n = self.physical(i as u8);
            self.set_register(n, F80::from_bits(word(at + 8), m));
        }
        self.update_summary();
    }
}
