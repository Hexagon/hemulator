//! Machine code of the 68000 (written from Motorola's "M68000 Family Programmer's
//! Reference Manual")

/// A place in the code that jumps can go to, before it is known where it is
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Label(usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    B,
    W,
    L,
}
pub use Size::*;

impl Size {
    fn bits(self) -> u16 {
        (self as u16) << 6
    }
}

/// An operand
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ea {
    D(u8),
    A(u8),
    /// `(An)`
    At(u8),
    /// `(An)+`
    Inc(u8),
    /// `-(An)`
    Dec(u8),
    /// `n(An)`
    Off(i16, u8),
    /// `n(An,Dm.L)`
    Index(i8, u8, u8),
    Abs(u32),
    /// The address of a label, with something added
    At32(Label, u32),
    Imm(i32),
    /// The address of a label as a number
    ImmLabel(Label),
}
pub use Ea::*;

/// The stack pointer
pub const SP: u8 = 7;
pub const PUSH: Ea = Dec(SP);
pub const POP: Ea = Inc(SP);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cond {
    Always = 0,
    /// Unsigned: higher, lower or same, carry clear, carry set
    Hi = 2,
    Ls = 3,
    Cc = 4,
    Cs = 5,
    Ne = 6,
    Eq = 7,
    /// Overflow, which is also a quotient with more than 16 bits
    Vc = 8,
    Vs = 9,
    Pl = 10,
    Mi = 11,
    Ge = 12,
    Lt = 13,
    Gt = 14,
    Le = 15,
}

impl Cond {
    pub fn opposite(self) -> Self {
        use Cond::*;
        match self {
            Always => Always,
            Hi => Ls,
            Ls => Hi,
            Cc => Cs,
            Cs => Cc,
            Ne => Eq,
            Eq => Ne,
            Vc => Vs,
            Vs => Vc,
            Pl => Mi,
            Mi => Pl,
            Ge => Lt,
            Lt => Ge,
            Gt => Le,
            Le => Gt,
        }
    }

    /// The same with the operands the other way round
    pub fn swapped(self) -> Self {
        use Cond::*;
        match self {
            Ge => Le,
            Le => Ge,
            Gt => Lt,
            Lt => Gt,
            other => other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    And,
    Or,
    Cmp,
    Eor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shift {
    /// Arithmetic
    Asr,
    Lsr,
    Lsl,
    Roxr,
    Roxl,
    Ror,
    Rol,
}

enum Fix {
    Relative,
    Absolute(u32),
}

/// The code so far
pub struct Asm {
    pub origin: u32,
    pub code: Vec<u8>,
    labels: Vec<Option<u32>>,
    fixes: Vec<(usize, Label, Fix)>,
}

impl Asm {
    pub fn new(origin: u32) -> Self {
        Self {
            origin,
            code: Vec::new(),
            labels: Vec::new(),
            fixes: Vec::new(),
        }
    }

    pub fn here(&self) -> u32 {
        self.origin + self.code.len() as u32
    }

    pub fn label(&mut self) -> Label {
        self.labels.push(None);
        Label(self.labels.len() - 1)
    }

    /// A label that is where the code is now
    pub fn mark(&mut self) -> Label {
        let label = self.label();
        self.bind(label);
        label
    }

    pub fn bind(&mut self, label: Label) {
        let here = self.here();
        self.bind_to(label, here);
    }

    pub fn bind_to(&mut self, label: Label, address: u32) {
        self.labels[label.0] = Some(address);
    }

    pub fn address(&self, label: Label) -> Option<u32> {
        self.labels[label.0]
    }

    pub fn word(&mut self, val: u16) {
        self.code.extend(val.to_be_bytes());
    }

    pub fn long(&mut self, val: u32) {
        self.code.extend(val.to_be_bytes());
    }

    pub fn long_label(&mut self, label: Label) {
        self.fix(label, Fix::Absolute(0));
        self.long(0);
    }

    pub fn bytes(&mut self, bytes: &[u8]) {
        self.code.extend(bytes);
    }

    pub fn align(&mut self) {
        if !self.code.len().is_multiple_of(2) {
            self.code.push(0);
        }
    }

    fn fix(&mut self, label: Label, fix: Fix) {
        self.fixes.push((self.code.len(), label, fix));
    }

    /// Fill in all addresses. Gives nothing if a jump is too far.
    pub fn finish(&mut self) -> Option<()> {
        for (at, label, fix) in std::mem::take(&mut self.fixes) {
            let target = self.labels[label.0]?;
            match fix {
                Fix::Relative => {
                    let distance = target as i64 - (self.origin as i64 + at as i64);
                    let distance = i16::try_from(distance).ok()?;
                    self.code[at..at + 2].copy_from_slice(&distance.to_be_bytes());
                }
                Fix::Absolute(add) => {
                    self.code[at..at + 4].copy_from_slice(&(target + add).to_be_bytes());
                }
            }
        }
        Some(())
    }

    // --- Operands ---

    fn mode(ea: Ea) -> u16 {
        let (mode, reg) = match ea {
            D(n) => (0, n),
            A(n) => (1, n),
            At(n) | Off(0, n) => (2, n),
            Inc(n) => (3, n),
            Dec(n) => (4, n),
            Off(_, n) => (5, n),
            Index(_, n, _) => (6, n),
            Abs(address) if Self::is_short(address) => (7, 0),
            Abs(_) | At32(..) => (7, 1),
            Imm(_) | ImmLabel(_) => (7, 4),
        };
        mode << 3 | reg as u16
    }

    /// The address fits in 16 bits with a sign.
    fn is_short(address: u32) -> bool {
        let address = address & 0xFF_FFFF;
        !(0x8000..0xFF_8000).contains(&address)
    }

    fn extension(&mut self, ea: Ea, size: Size) {
        match ea {
            Off(0, _) => {}
            Off(offset, _) => self.word(offset as u16),
            Index(offset, _, d) => self.word((d as u16) << 12 | 0x800 | offset as u8 as u16),
            Abs(address) if Self::is_short(address) => self.word(address as u16),
            Abs(address) => self.long(address),
            At32(label, add) => {
                self.fix(label, Fix::Absolute(add));
                self.long(0);
            }
            ImmLabel(label) => self.long_label(label),
            Imm(val) => match size {
                B => self.word(val as u16 & 0xFF),
                W => self.word(val as u16),
                L => self.long(val as u32),
            },
            _ => {}
        }
    }

    fn one(&mut self, opcode: u16, ea: Ea, size: Size) {
        self.word(opcode | Self::mode(ea));
        self.extension(ea, size);
    }

    // --- Instructions ---

    /// MOVE, or a shorter one that does the same (the flags can differ after `A`)
    pub fn mov(&mut self, size: Size, from: Ea, to: Ea) {
        match (size, from, to) {
            (L, Imm(val @ -128..=127), D(n)) => {
                self.word(0x7000 | (n as u16) << 9 | val as u8 as u16);
                return;
            }
            (L, Imm(val), A(n)) if i16::try_from(val).is_ok() => {
                self.word(0x307C | (n as u16) << 9);
                self.word(val as u16);
                return;
            }
            _ => {}
        }
        let bits = match size {
            B => 0x1000,
            W => 0x3000,
            L => 0x2000,
        };
        let target = Self::mode(to);
        let target = (target & 7) << 9 | (target >> 3) << 6;
        self.word(bits | target | Self::mode(from));
        self.extension(from, size);
        self.extension(to, size);
    }

    /// `to = to op from`. One of them is a register, or `from` is a number.
    pub fn op(&mut self, op: Op, size: Size, from: Ea, to: Ea) {
        if let (Op::Add | Op::Sub, Imm(val), false) = (op, from, matches!(to, Imm(_))) {
            // ADDQ and SUBQ
            let is_add = (op == Op::Add) == (val > 0);
            if (1..=8).contains(&val.unsigned_abs()) {
                let data = (val.unsigned_abs() as u16 & 7) << 9;
                let opcode = if is_add { 0x5000 } else { 0x5100 };
                self.one(opcode | data | size.bits(), to, size);
                return;
            }
        }
        let base = match op {
            Op::Or => 0x8000,
            Op::Sub => 0x9000,
            Op::Cmp | Op::Eor => 0xB000,
            Op::And => 0xC000,
            Op::Add => 0xD000,
        };
        match (from, to) {
            (from, A(n)) => {
                let mode = if size == L { 0x1C0 } else { 0xC0 };
                self.one(base | (n as u16) << 9 | mode, from, size);
            }
            (Imm(_), to) if op != Op::Cmp || !matches!(to, D(_)) || size != L => {
                let opcode = match op {
                    Op::Or => 0x0000,
                    Op::And => 0x0200,
                    Op::Sub => 0x0400,
                    Op::Add => 0x0600,
                    Op::Eor => 0x0A00,
                    Op::Cmp => 0x0C00,
                };
                self.word(opcode | size.bits() | Self::mode(to));
                self.extension(from, size);
                self.extension(to, size);
            }
            (D(n), D(to)) if op == Op::Eor => {
                self.one(0xB100 | (n as u16) << 9 | size.bits(), D(to), size);
            }
            (from, D(n)) => self.one(base | (n as u16) << 9 | size.bits(), from, size),
            (D(n), to) => self.one(base | 0x100 | (n as u16) << 9 | size.bits(), to, size),
            _ => unreachable!("no such instruction: {op:?} {from:?}, {to:?}"),
        }
    }

    pub fn shift(&mut self, shift: Shift, size: Size, count: Ea, d: u8) {
        let bits = match shift {
            Shift::Asr => 0x000,
            Shift::Lsr => 0x008,
            Shift::Lsl => 0x108,
            Shift::Roxr => 0x010,
            Shift::Roxl => 0x110,
            Shift::Ror => 0x018,
            Shift::Rol => 0x118,
        };
        let count = match count {
            Imm(n) => {
                debug_assert!((1..=8).contains(&n));
                (n as u16 & 7) << 9
            }
            D(n) => (n as u16) << 9 | 0x20,
            _ => unreachable!("no such shift"),
        };
        self.word(0xE000 | bits | count | size.bits() | d as u16);
    }

    pub fn mulu(&mut self, from: Ea, d: u8) {
        self.one(0xC0C0 | (d as u16) << 9, from, W);
    }

    pub fn muls(&mut self, from: Ea, d: u8) {
        self.one(0xC1C0 | (d as u16) << 9, from, W);
    }

    pub fn divu(&mut self, from: Ea, d: u8) {
        self.one(0x80C0 | (d as u16) << 9, from, W);
    }

    /// Sign of a byte to a word, or of a word to a long
    pub fn ext(&mut self, to: Size, d: u8) {
        self.word(if to == L { 0x48C0 } else { 0x4880 } | d as u16);
    }

    pub fn swap(&mut self, d: u8) {
        self.word(0x4840 | d as u16);
    }

    pub fn tst(&mut self, size: Size, ea: Ea) {
        self.one(0x4A00 | size.bits(), ea, size);
    }

    pub fn clr(&mut self, size: Size, ea: Ea) {
        match (size, ea) {
            (L, D(_)) => self.mov(L, Imm(0), ea),
            _ => self.one(0x4200 | size.bits(), ea, size),
        }
    }

    pub fn neg(&mut self, size: Size, ea: Ea) {
        self.one(0x4400 | size.bits(), ea, size);
    }

    pub fn not(&mut self, size: Size, ea: Ea) {
        self.one(0x4600 | size.bits(), ea, size);
    }

    /// `to = to + from + X`, for registers
    pub fn addx(&mut self, size: Size, from: u8, to: u8) {
        self.word(0xD100 | (to as u16) << 9 | size.bits() | from as u16);
    }

    /// Set the bit `n`
    pub fn btst(&mut self, n: u8, ea: Ea) {
        self.word(0x0800 | Self::mode(ea));
        self.word(n as u16);
        self.extension(ea, B);
    }

    pub fn exg(&mut self, x: Ea, y: Ea) {
        let (bits, x, y) = match (x, y) {
            (D(x), D(y)) => (0xC140, x, y),
            (A(x), A(y)) => (0xC148, x, y),
            (D(x), A(y)) | (A(y), D(x)) => (0xC188, x, y),
            _ => unreachable!("only registers"),
        };
        self.word(bits | (x as u16) << 9 | y as u16);
    }

    pub fn lea(&mut self, ea: Ea, a: u8) {
        self.one(0x41C0 | (a as u16) << 9, ea, L);
    }

    pub fn pea(&mut self, ea: Ea) {
        self.one(0x4840, ea, L);
    }

    pub fn jsr(&mut self, ea: Ea) {
        self.one(0x4E80, ea, L);
    }

    pub fn call(&mut self, label: Label) {
        self.jsr(At32(label, 0));
    }

    pub fn jmp(&mut self, ea: Ea) {
        self.one(0x4EC0, ea, L);
    }

    pub fn branch(&mut self, cond: Cond, label: Label) {
        self.word(0x6000 | (cond as u16) << 8);
        self.fix(label, Fix::Relative);
        self.word(0);
    }

    /// Subtract 1 of the lower word, and jump unless it was 0.
    pub fn dbra(&mut self, d: u8, label: Label) {
        self.word(0x51C8 | d as u16);
        self.fix(label, Fix::Relative);
        self.word(0);
    }

    /// Set the byte to 0xFF or 0.
    pub fn set(&mut self, cond: Cond, ea: Ea) {
        self.one(0x50C0 | (cond as u16) << 8, ea, B);
    }

    pub fn link(&mut self, a: u8, size: u16) {
        self.word(0x4E50 | a as u16);
        self.word(size.wrapping_neg());
    }

    pub fn unlk(&mut self, a: u8) {
        self.word(0x4E58 | a as u16);
    }

    /// Registers as bits: D0 is bit 0 and A7 is bit 15
    pub fn push_all(&mut self, registers: u16) {
        self.word(0x48E7);
        self.word(registers.reverse_bits());
    }

    pub fn pop_all(&mut self, registers: u16) {
        self.word(0x4CDF);
        self.word(registers);
    }

    /// Write many registers to memory.
    pub fn store_all(&mut self, registers: u16, ea: Ea) {
        self.word(0x48C0 | Self::mode(ea));
        self.word(registers);
        self.extension(ea, L);
    }

    pub fn load_all(&mut self, ea: Ea, registers: u16) {
        self.word(0x4CC0 | Self::mode(ea));
        self.word(registers);
        self.extension(ea, L);
    }

    pub fn set_status(&mut self, val: u16) {
        self.word(0x46FC);
        self.word(val);
    }

    pub fn stop(&mut self, status: u16) {
        self.word(0x4E72);
        self.word(status);
    }

    pub fn reset(&mut self) {
        self.word(0x4E70);
    }

    pub fn rte(&mut self) {
        self.word(0x4E73);
    }

    pub fn rts(&mut self) {
        self.word(0x4E75);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::disasm_68000::disassemble_68000;

    /// What the disassembler makes of it
    fn text(write: impl FnOnce(&mut Asm)) -> String {
        let mut asm = Asm::new(0x1000);
        write(&mut asm);
        asm.finish().unwrap();
        let code = asm.code;
        let mut read = |at: u32| {
            let at = (at - 0x1000) as usize;
            code.get(at..at + 2)
                .map_or(0, |b| u16::from_be_bytes([b[0], b[1]]))
        };
        let instruction = disassemble_68000(&mut read, 0x1000);
        assert_eq!(instruction.bytes.len(), code.len(), "{instruction:?}");
        instruction.mnemonic.to_lowercase()
    }

    #[test]
    fn the_disassembler_agrees() {
        let lines = [
            text(|a| a.mov(L, Imm(5), D(3))),
            text(|a| a.mov(L, Imm(500), D(3))),
            text(|a| a.mov(L, Off(8, 2), PUSH)),
            text(|a| a.mov(W, D(1), Abs(0x80_0002))),
            text(|a| a.mov(B, Index(4, 0, 1), D(0))),
            text(|a| a.op(Op::Add, L, Imm(4), A(7))),
            text(|a| a.op(Op::Sub, L, Imm(1), D(0))),
            text(|a| a.op(Op::Add, L, Imm(100), D(0))),
            text(|a| a.op(Op::Cmp, L, Off(-4, 6), D(0))),
            text(|a| a.op(Op::Or, W, D(2), At(1))),
            text(|a| a.op(Op::Eor, L, D(1), D(0))),
            text(|a| a.shift(Shift::Lsl, L, Imm(8), 0)),
            text(|a| a.shift(Shift::Asr, L, D(1), 0)),
            text(|a| a.muls(D(1), 0)),
            text(|a| a.lea(Off(12, 7), 7)),
            text(|a| a.push_all(0x04C4)),
            text(|a| a.pop_all(0x04C4)),
            text(|a| a.link(6, 8)),
            text(|a| a.jsr(Abs(0x1234))),
            text(|a| a.set(Cond::Ge, D(0))),
            text(|a| {
                let here = a.mark();
                a.branch(Cond::Ne, here)
            }),
            text(|a| {
                let here = a.mark();
                a.dbra(2, here)
            }),
        ];
        let expected = "\
            moveq #$05,d3\n\
            move.l #$000001f4,d3\n\
            move.l ($8,a2),-(sp)\n\
            move.w d1,($800002).l\n\
            move.b ($4,a0,d1.l),d0\n\
            addq.l #4,sp\n\
            subq.l #1,d0\n\
            addi.l #$00000064,d0\n\
            cmp.l (-$4,a6),d0\n\
            or.w d2,(a1)\n\
            eor.l d1,d0\n\
            lsl.l #8,d0\n\
            asr.l d1,d0\n\
            muls.w d1,d0\n\
            lea ($c,sp),sp\n\
            movem.l d2/d6-d7/a2,-(sp)\n\
            movem.l (sp)+,d2/d6-d7/a2\n\
            link a6,#-$8\n\
            jsr ($001234).w\n\
            sge d0\n\
            bne.w $001000\n\
            dbra d2,$001000";
        assert_eq!(lines.join("\n"), expected);
    }
}
