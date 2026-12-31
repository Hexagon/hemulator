//! Machine code to operations
//!
//! A block starts at any instruction and ends at a control transfer, at the
//! end of the page, or at an instruction that `step` has to execute.

use super::ops::*;
use super::*;

/// Operations in a block at most
const MAX_OPS: usize = 48;

/// Clock cycles by kind of instruction, with the operands in the cache
struct Clocks {
    /// Register to register
    simple: u16,
    load: u16,
    store: u16,
    /// ALU with a memory source, and with a memory destination
    alu_load: u16,
    alu_store: u16,
    shift: u16,
    /// Conditional jumps are averaged over taken and not taken
    jcc: u16,
    jmp: u16,
    call: u16,
    ret: u16,
    push: u16,
    pop: u16,
    push_all: u16,
    leave: u16,
    /// Segment register loads; far JMP, CALL and RET
    segment: u16,
    far: u16,
    mul: u16,
    /// Division by operand size: 8, 16, 32 bits
    div: [u16; 3],
    extend: u16,
    bit: u16,
    scan: u16,
    string: u16,
    /// Repeated MOVS, STOS, LODS, CMPS, SCAS: per round
    rep: [u32; 5],
    /// Two simple instructions can execute at once
    pairs: bool,
}

const I386: Clocks = Clocks {
    simple: 2,
    load: 4,
    store: 2,
    alu_load: 6,
    alu_store: 7,
    shift: 3,
    jcc: 6,
    jmp: 8,
    call: 8,
    ret: 11,
    push: 2,
    pop: 4,
    push_all: 20,
    leave: 4,
    segment: 7,
    far: 24,
    mul: 20,
    div: [16, 24, 40],
    extend: 4,
    bit: 6,
    scan: 14,
    string: 7,
    rep: [4, 5, 6, 9, 8],
    pairs: false,
};

const I486: Clocks = Clocks {
    simple: 1,
    load: 1,
    store: 1,
    alu_load: 2,
    alu_store: 3,
    shift: 2,
    jcc: 2,
    jmp: 3,
    call: 3,
    ret: 5,
    push: 1,
    pop: 1,
    push_all: 11,
    leave: 5,
    segment: 5,
    far: 16,
    mul: 15,
    div: [16, 24, 40],
    extend: 3,
    bit: 5,
    scan: 10,
    string: 6,
    rep: [3, 4, 4, 7, 5],
    pairs: false,
};

const PENTIUM: Clocks = Clocks {
    simple: 1,
    load: 1,
    store: 1,
    alu_load: 2,
    alu_store: 3,
    shift: 1,
    jcc: 1,
    jmp: 1,
    call: 1,
    ret: 2,
    push: 1,
    pop: 1,
    push_all: 5,
    leave: 3,
    segment: 3,
    far: 5,
    mul: 10,
    div: [17, 25, 41],
    extend: 3,
    bit: 5,
    scan: 10,
    string: 3,
    rep: [1, 1, 3, 4, 4],
    pairs: true,
};

/// How an instruction goes through the two Pentium pipes
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pipe {
    /// Either pipe
    Both,
    /// Only the second of a pair (jumps)
    Second,
    Alone,
}

/// Choose a handler by operand size; also by an operation
macro_rules! by_size {
    ($w:expr, $f:ident $(, $c:tt)*) => {
        match $w {
            1 => Cpu8086::<M>::$f::<$($c,)* 1>,
            2 => Cpu8086::<M>::$f::<$($c,)* 2>,
            _ => Cpu8086::<M>::$f::<$($c,)* 4>,
        }
    };
}

/// For operands of 2 or 4 bytes
macro_rules! by_word {
    // The size before the other parameter
    ($w:expr, $f:ident, _, $c:tt) => {
        match $w {
            2 => Cpu8086::<M>::$f::<2, $c>,
            _ => Cpu8086::<M>::$f::<4, $c>,
        }
    };
    ($w:expr, $f:ident $(, $c:tt)*) => {
        match $w {
            2 => Cpu8086::<M>::$f::<$($c,)* 2>,
            _ => Cpu8086::<M>::$f::<$($c,)* 4>,
        }
    };
}

macro_rules! alu {
    ($op:expr, $w:expr, $f:ident) => {
        match $op {
            ADD => by_size!($w, $f, ADD),
            OR => by_size!($w, $f, OR),
            ADC => by_size!($w, $f, ADC),
            SBB => by_size!($w, $f, SBB),
            AND => by_size!($w, $f, AND),
            SUB => by_size!($w, $f, SUB),
            XOR => by_size!($w, $f, XOR),
            CMP => by_size!($w, $f, CMP),
            _ => by_size!($w, $f, TEST),
        }
    };
}

macro_rules! shifts {
    ($op:expr, $w:expr, $f:ident) => {
        match $op {
            0 => by_size!($w, $f, 0),
            1 => by_size!($w, $f, 1),
            2 => by_size!($w, $f, 2),
            3 => by_size!($w, $f, 3),
            5 => by_size!($w, $f, 5),
            7 => by_size!($w, $f, 7),
            _ => by_size!($w, $f, 4),
        }
    };
}

macro_rules! bits {
    ($op:expr, $w:expr, $f:ident) => {
        match $op {
            0 => by_word!($w, $f, 0),
            1 => by_word!($w, $f, 1),
            2 => by_word!($w, $f, 2),
            _ => by_word!($w, $f, 3),
        }
    };
}

macro_rules! conditions {
    ($cc:expr, $f:ident $(, $c:tt)*) => {
        match $cc & 15 {
            0 => Cpu8086::<M>::$f::<$($c,)* 0>,
            1 => Cpu8086::<M>::$f::<$($c,)* 1>,
            2 => Cpu8086::<M>::$f::<$($c,)* 2>,
            3 => Cpu8086::<M>::$f::<$($c,)* 3>,
            4 => Cpu8086::<M>::$f::<$($c,)* 4>,
            5 => Cpu8086::<M>::$f::<$($c,)* 5>,
            6 => Cpu8086::<M>::$f::<$($c,)* 6>,
            7 => Cpu8086::<M>::$f::<$($c,)* 7>,
            8 => Cpu8086::<M>::$f::<$($c,)* 8>,
            9 => Cpu8086::<M>::$f::<$($c,)* 9>,
            10 => Cpu8086::<M>::$f::<$($c,)* 10>,
            11 => Cpu8086::<M>::$f::<$($c,)* 11>,
            12 => Cpu8086::<M>::$f::<$($c,)* 12>,
            13 => Cpu8086::<M>::$f::<$($c,)* 13>,
            14 => Cpu8086::<M>::$f::<$($c,)* 14>,
            _ => Cpu8086::<M>::$f::<$($c,)* 15>,
        }
    };
}

macro_rules! strings {
    ($op:expr, $w:expr, $a32:expr, $f:ident) => {
        match ($op, $a32) {
            (0, false) => strings!(@ $w, $f, 0, false),
            (1, false) => strings!(@ $w, $f, 1, false),
            (2, false) => strings!(@ $w, $f, 2, false),
            (3, false) => strings!(@ $w, $f, 3, false),
            (_, false) => strings!(@ $w, $f, 4, false),
            (0, true) => strings!(@ $w, $f, 0, true),
            (1, true) => strings!(@ $w, $f, 1, true),
            (2, true) => strings!(@ $w, $f, 2, true),
            (3, true) => strings!(@ $w, $f, 3, true),
            (_, true) => strings!(@ $w, $f, 4, true),
        }
    };
    (@ $w:expr, $f:ident, $op:tt, $a:tt) => {
        match $w {
            1 => Cpu8086::<M>::$f::<$op, 1, $a>,
            2 => Cpu8086::<M>::$f::<$op, 2, $a>,
            _ => Cpu8086::<M>::$f::<$op, 4, $a>,
        }
    };
}

/// Reads the bytes of one instruction
struct Reader<'a> {
    code: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn u8(&mut self) -> Option<u8> {
        let v = *self.code.get(self.at)?;
        self.at += 1;
        Some(v)
    }

    /// An immediate or displacement of `w` bytes
    fn get(&mut self, w: u32) -> Option<u32> {
        let mut v = 0;
        for i in 0..w {
            v |= (self.u8()? as u32) << (8 * i);
        }
        Some(v)
    }

    fn signed_byte(&mut self) -> Option<u32> {
        Some(self.u8()? as i8 as u32)
    }
}

/// What the prefixes say
struct Prefixes {
    segment: Option<u8>,
    /// Operand size in bytes: 2 or 4
    w: u32,
    a32: bool,
    /// F2 or F3
    repeat: Option<u8>,
}

/// The rest of a decoded instruction
pub(super) struct Decoded<M: Memory8086> {
    handler: Handler<M>,
    cycles: u16,
    pipe: Pipe,
    /// Registers read and written, one bit each, for pairing
    reads: u8,
    writes: u8,
    /// The last of the block
    ends: bool,
}

const NO_OP: Op = Op {
    imm: 0,
    disp: 0,
    mask: u32::MAX,
    base: ZERO,
    index: ZERO,
    scale: 0,
    seg: 3,
    reg: 0,
    rm: 0,
    at: 0,
    next: 0,
    cycles: 0,
};

impl<M: Memory8086> Cpu8086<M> {
    /// Decode the block for `key`, which is an offset in RAM and mode bits
    pub(super) fn decode_block(&self, key: u64) -> Option<Block<M>> {
        let offset = key as u32 as usize;
        let page_end = (offset / PAGE_SIZE + 1) * PAGE_SIZE;
        let code = self.memory.ram().get(offset..page_end)?;
        let clocks = if self.model.supports_pentium_instructions() {
            &PENTIUM
        } else if self.model.supports_80486_instructions() {
            &I486
        } else {
            &I386
        };
        let in_page = offset % PAGE_SIZE;
        let mut ops: Vec<(Handler<M>, Op)> = Vec::new();
        let mut at = 0;
        let mut cycles = 0;
        // The previous instruction, if it waits in the first pipe
        let mut waiting: Option<u8> = None;
        let mut ended = false;
        while ops.len() < MAX_OPS {
            let mut op = NO_OP;
            let mut reader = Reader { code, at };
            let decoded = self.decode(&mut reader, &mut op, key, clocks, in_page);
            let Some(d) = decoded else {
                // It goes on in the next page
                if ops.is_empty() {
                    ops.push((Self::other, op));
                    at = code.len();
                    ended = true;
                }
                break;
            };
            op.at = at as u16;
            op.next = reader.at as u16;
            at = reader.at;
            let paired = clocks.pairs
                && d.cycles == 1
                && d.pipe != Pipe::Alone
                && waiting.is_some_and(|written| written & (d.reads | d.writes) == 0);
            if !paired {
                cycles += d.cycles;
            }
            waiting = (!paired && d.pipe == Pipe::Both && d.cycles == 1).then_some(d.writes);
            op.cycles = cycles;
            if !Self::fuse(&mut ops, d.handler, op) {
                ops.push((d.handler, op));
            }
            if d.ends {
                ended = true;
                break;
            }
            if at >= code.len() {
                break;
            }
        }
        if !ended {
            let mut op = NO_OP;
            op.at = at as u16;
            op.next = at as u16;
            op.cycles = cycles;
            op.imm = at as u32;
            op.mask = if key & MODE_CODE32 != 0 {
                u32::MAX
            } else {
                0xFFFF
            };
            op.scale = if at < code.len() { 0 } else { 2 };
            ops.push((Self::go_on, op));
        }
        Some(Block {
            ops,
            key,
            len: at as u32,
            pieces: CodeWatch::mask(offset, at),
            generation: 0,
            links: [Cell::new((NO_BLOCK, 0)), Cell::new((NO_BLOCK, 0))],
            #[cfg(x86_jit)]
            native: Cell::new(0),
            #[cfg(x86_jit)]
            heat: Cell::new(0),
        })
    }

    /// The handlers that native code replaces (`jit.rs`), by their address
    #[cfg(x86_jit)]
    pub(super) fn native_kinds() -> HashMap<usize, jit::Kind> {
        use jit::Kind;
        let mut kinds = HashMap::new();
        let mut add = |handler: Handler<M>, kind: Kind| {
            kinds.insert(handler as usize, kind);
        };
        add(Self::go_on, Kind::GoOn);
        add(Self::jmp, Kind::Jmp);
        for w in [1, 2, 4] {
            add(by_size!(w, mov_reg_reg), Kind::MovRegReg(w));
            add(by_size!(w, mov_reg_imm), Kind::MovRegImm(w));
            for op in [ADD, OR, ADC, SBB, AND, SUB, XOR, CMP, TEST] {
                add(alu!(op, w, alu_reg_reg), Kind::AluRegReg(op, w));
                add(alu!(op, w, alu_reg_imm), Kind::AluRegImm(op, w));
            }
            add(by_size!(w, unary_reg, INC), Kind::UnaryReg(INC, w));
            add(by_size!(w, unary_reg, DEC), Kind::UnaryReg(DEC, w));
            add(by_size!(w, unary_reg, NOT), Kind::UnaryReg(NOT, w));
            add(by_size!(w, unary_reg, NEG), Kind::UnaryReg(NEG, w));
        }
        for w in [1, 2, 4] {
            add(by_size!(w, mov_reg_mem), Kind::MovRegMem(w));
            add(by_size!(w, mov_mem_reg), Kind::MovMemReg(w));
            add(by_size!(w, mov_mem_imm), Kind::MovMemImm(w));
            for op in [ADD, OR, ADC, SBB, AND, SUB, XOR, CMP, TEST] {
                add(alu!(op, w, alu_reg_mem), Kind::AluRegMem(op, w));
            }
            for op in [ADD, OR, ADC, SBB, AND, SUB, XOR, CMP, TEST] {
                add(alu!(op, w, alu_mem_reg), Kind::AluMemReg(op, w));
                add(alu!(op, w, alu_mem_imm), Kind::AluMemImm(op, w));
            }
            for op in [4, 5, 7] {
                add(shifts!(op, w, shift_reg_imm), Kind::ShiftRegImm(op, w));
                add(shifts!(op, w, shift_mem_imm), Kind::ShiftMemImm(op, w));
            }
            add(by_size!(w, unary_mem, INC), Kind::UnaryMem(INC, w));
            add(by_size!(w, unary_mem, DEC), Kind::UnaryMem(DEC, w));
            add(by_size!(w, unary_mem, NOT), Kind::UnaryMem(NOT, w));
            add(by_size!(w, unary_mem, NEG), Kind::UnaryMem(NEG, w));
        }
        for w in [2, 4] {
            add(by_word!(w, lea), Kind::Lea(w));
            add(by_word!(w, push_reg), Kind::PushReg(w));
            add(by_word!(w, push_imm), Kind::PushImm(w));
            add(by_word!(w, pop_reg), Kind::PopReg(w));
            add(by_word!(w, call), Kind::CallNear(w));
            add(by_word!(w, ret), Kind::RetNear(w));
            add(by_word!(w, jmp_reg), Kind::JmpReg(w));
            add(by_word!(w, jmp_mem), Kind::JmpMem(w));
            add(by_word!(w, call_reg), Kind::CallReg(w));
            add(by_word!(w, call_mem), Kind::CallMem(w));
        }
        add(
            Self::extend_reg::<false, 1, 2>,
            Kind::ExtendReg(false, 1, 2),
        );
        add(
            Self::extend_reg::<false, 1, 4>,
            Kind::ExtendReg(false, 1, 4),
        );
        add(
            Self::extend_reg::<false, 2, 2>,
            Kind::ExtendReg(false, 2, 2),
        );
        add(
            Self::extend_reg::<false, 2, 4>,
            Kind::ExtendReg(false, 2, 4),
        );
        add(Self::extend_reg::<true, 1, 2>, Kind::ExtendReg(true, 1, 2));
        add(Self::extend_reg::<true, 1, 4>, Kind::ExtendReg(true, 1, 4));
        add(Self::extend_reg::<true, 2, 2>, Kind::ExtendReg(true, 2, 2));
        add(Self::extend_reg::<true, 2, 4>, Kind::ExtendReg(true, 2, 4));
        add(
            Self::extend_mem::<false, 1, 2>,
            Kind::ExtendMem(false, 1, 2),
        );
        add(
            Self::extend_mem::<false, 1, 4>,
            Kind::ExtendMem(false, 1, 4),
        );
        add(
            Self::extend_mem::<false, 2, 2>,
            Kind::ExtendMem(false, 2, 2),
        );
        add(
            Self::extend_mem::<false, 2, 4>,
            Kind::ExtendMem(false, 2, 4),
        );
        add(Self::extend_mem::<true, 1, 2>, Kind::ExtendMem(true, 1, 2));
        add(Self::extend_mem::<true, 1, 4>, Kind::ExtendMem(true, 1, 4));
        add(Self::extend_mem::<true, 2, 2>, Kind::ExtendMem(true, 2, 2));
        add(Self::extend_mem::<true, 2, 4>, Kind::ExtendMem(true, 2, 4));
        // The parity conditions (10 and 11) stay with their handlers
        for cc in (0..16).filter(|cc| cc >> 1 != 5) {
            add(conditions!(cc, jcc), Kind::Jcc(cc));
            add(
                conditions!(cc, cmp_reg_reg_jcc, CMP),
                Kind::CmpRegRegJcc(CMP, cc),
            );
            add(
                conditions!(cc, cmp_reg_reg_jcc, TEST),
                Kind::CmpRegRegJcc(TEST, cc),
            );
            add(
                conditions!(cc, cmp_reg_imm_jcc, CMP),
                Kind::CmpRegImmJcc(CMP, cc),
            );
            add(
                conditions!(cc, cmp_reg_imm_jcc, TEST),
                Kind::CmpRegImmJcc(TEST, cc),
            );
        }
        kinds
    }

    /// Join CMP or TEST on 32-bit registers with the conditional jump after it
    fn fuse(ops: &mut [(Handler<M>, Op)], handler: Handler<M>, op: Op) -> bool {
        // Jcc is marked in `base`, comparisons in `index`
        if op.base != JCC_MARK {
            return false;
        }
        let Some((last_handler, last)) = ops.last_mut() else {
            return false;
        };
        let _ = handler;
        let cc = op.rm;
        let (kind, disp, index) = (last.index, last.imm, last.reg);
        let new: Handler<M> = match kind {
            FUSE_CMP_RR => conditions!(cc, cmp_reg_reg_jcc, CMP),
            FUSE_CMP_RI => conditions!(cc, cmp_reg_imm_jcc, CMP),
            FUSE_TEST_RR => conditions!(cc, cmp_reg_reg_jcc, TEST),
            FUSE_TEST_RI => conditions!(cc, cmp_reg_imm_jcc, TEST),
            _ => return false,
        };
        *last_handler = new;
        *last = Op {
            disp,
            index,
            rm: last.rm,
            base: ZERO,
            at: last.at,
            ..op
        };
        true
    }

    /// Decode one instruction. `None` when it goes beyond the page.
    fn decode(
        &self,
        code: &mut Reader,
        op: &mut Op,
        key: u64,
        clocks: &Clocks,
        in_page: usize,
    ) -> Option<Decoded<M>> {
        let code32 = key & MODE_CODE32 != 0;
        let mut p = Prefixes {
            segment: None,
            w: if code32 { 4 } else { 2 },
            a32: code32,
            repeat: None,
        };
        let start = code.at;
        let opcode = loop {
            match code.u8()? {
                b @ (0x26 | 0x2E | 0x36 | 0x3E) => p.segment = Some(b >> 3 & 3),
                b @ (0x64 | 0x65) => p.segment = Some(b - 0x60),
                0x66 => p.w = if code32 { 2 } else { 4 },
                0x67 => p.a32 = !code32,
                b @ (0xF2 | 0xF3) => p.repeat = Some(b),
                b => break b,
            }
            if code.at - start > 14 {
                return Some(self.leave_to_step());
            }
        };
        if p.repeat.is_some() && !matches!(opcode, 0xA4..=0xA7 | 0xAA..=0xAF) {
            // SSE instructions on one number
            if opcode == 0x0F && self.model.supports_sse_instructions() {
                let opcode = code.u8()?;
                if Self::is_sse_opcode(opcode) {
                    return self.decode_sse_operands(opcode, true, code, op, &p);
                }
            }
            return Some(self.leave_to_step());
        }
        let w = p.w;
        // Byte or full size, by bit 0 of the opcode
        let bw = if opcode & 1 == 0 { 1 } else { w };
        let simple = |handler: Handler<M>, reads: u8, writes: u8| Decoded {
            handler,
            cycles: clocks.simple,
            pipe: Pipe::Both,
            reads,
            writes,
            ends: false,
        };
        let alone = |handler: Handler<M>, cycles: u16| Decoded {
            handler,
            cycles,
            pipe: Pipe::Alone,
            reads: 0,
            writes: 0,
            ends: false,
        };
        // An operand size prefix keeps an instruction from pairing
        let prefixed = code.at - start > 1;
        let pairing = |mut d: Decoded<M>| {
            if prefixed {
                d.pipe = Pipe::Alone;
            }
            d
        };
        Some(match opcode {
            // ALU
            0x00..=0x3F if opcode & 7 < 6 => {
                let kind = opcode as u32 >> 3;
                if opcode & 4 != 0 {
                    op.rm = 0;
                    op.imm = code.get(bw)?;
                    if w == 4 && bw == 4 && kind == CMP {
                        op.index = FUSE_CMP_RI;
                    }
                    let writes = if kind == CMP { 0 } else { 1 };
                    return Some(pairing(simple(alu!(kind, bw, alu_reg_imm), 1, writes)));
                }
                let register = self.mod_rm(code, op, &p)?;
                if register {
                    if opcode & 2 != 0 {
                        std::mem::swap(&mut op.reg, &mut op.rm);
                    }
                    if bw == 4 && kind == CMP {
                        op.index = FUSE_CMP_RR;
                    }
                    let (rm, reg) = (bit(op.rm, bw), bit(op.reg, bw));
                    let writes = if kind == CMP { 0 } else { rm };
                    pairing(simple(alu!(kind, bw, alu_reg_reg), rm | reg, writes))
                } else if opcode & 2 != 0 {
                    alone(alu!(kind, bw, alu_reg_mem), clocks.alu_load)
                } else {
                    let cycles = if kind == CMP {
                        clocks.alu_load
                    } else {
                        clocks.alu_store
                    };
                    alone(alu!(kind, bw, alu_mem_reg), cycles)
                }
            }
            0x40..=0x4F => {
                op.rm = opcode & 7;
                let r = 1 << op.rm;
                pairing(if opcode < 0x48 {
                    simple(by_word!(w, unary_reg, INC), r, r)
                } else {
                    simple(by_word!(w, unary_reg, DEC), r, r)
                })
            }
            0x50..=0x57 => {
                op.rm = opcode & 7;
                let mut d = simple(by_word!(w, push_reg), 1 << op.rm, 0);
                d.cycles = clocks.push;
                pairing(d)
            }
            0x58..=0x5F => {
                op.rm = opcode & 7;
                let mut d = simple(by_word!(w, pop_reg), 0, 1 << op.rm);
                d.cycles = clocks.pop;
                pairing(d)
            }
            0x06 | 0x0E | 0x16 | 0x1E => {
                op.reg = opcode >> 3;
                alone(by_word!(w, push_seg), clocks.push)
            }
            0x60 => alone(by_word!(w, push_all), clocks.push_all),
            0x61 => alone(by_word!(w, pop_all), clocks.push_all),
            0x68 => {
                op.imm = code.get(w)?;
                pairing(simple(by_word!(w, push_imm), 0, 0))
            }
            0x6A => {
                op.imm = code.signed_byte()?;
                pairing(simple(by_word!(w, push_imm), 0, 0))
            }
            0x69 | 0x6B => {
                let register = self.mod_rm(code, op, &p)?;
                op.imm = if opcode == 0x69 {
                    code.get(w)?
                } else {
                    code.signed_byte()?
                };
                alone(
                    if register {
                        by_word!(w, imul_reg_reg_imm)
                    } else {
                        by_word!(w, imul_reg_mem_imm)
                    },
                    clocks.mul,
                )
            }
            0x70..=0x7F => {
                let to = code.signed_byte()?;
                self.jump_target(op, code.at, to, &p, in_page);
                self.conditional(op, opcode, clocks)
            }
            0x80..=0x83 => {
                let register = self.mod_rm(code, op, &p)?;
                let kind = op.reg as u32;
                op.imm = if opcode == 0x81 {
                    code.get(w)?
                } else {
                    code.signed_byte()?
                };
                if bw == 1 {
                    op.imm &= 0xFF;
                } else if bw == 2 {
                    op.imm &= 0xFFFF;
                }
                if register {
                    if bw == 4 && kind == CMP {
                        op.index = FUSE_CMP_RI;
                    }
                    let rm = bit(op.rm, bw);
                    let writes = if kind == CMP { 0 } else { rm };
                    pairing(simple(alu!(kind, bw, alu_reg_imm), rm, writes))
                } else {
                    let cycles = if kind == CMP {
                        clocks.alu_load
                    } else {
                        clocks.alu_store
                    };
                    alone(alu!(kind, bw, alu_mem_imm), cycles)
                }
            }
            0x84 | 0x85 => {
                if self.mod_rm(code, op, &p)? {
                    if bw == 4 {
                        op.index = FUSE_TEST_RR;
                    }
                    let used = bit(op.rm, bw) | bit(op.reg, bw);
                    pairing(simple(by_size!(bw, alu_reg_reg, TEST), used, 0))
                } else {
                    alone(by_size!(bw, alu_mem_reg, TEST), clocks.alu_load)
                }
            }
            0x86 | 0x87 => {
                if self.mod_rm(code, op, &p)? {
                    alone(by_size!(bw, xchg_reg), 3)
                } else {
                    alone(by_size!(bw, xchg_mem), 3)
                }
            }
            0x88 | 0x89 => {
                if self.mod_rm(code, op, &p)? {
                    let (rm, reg) = (bit(op.rm, bw), bit(op.reg, bw));
                    pairing(simple(by_size!(bw, mov_reg_reg), reg, rm))
                } else {
                    let mut d = simple(
                        by_size!(bw, mov_mem_reg),
                        address_registers(op) | bit(op.reg, bw),
                        0,
                    );
                    d.cycles = clocks.store;
                    pairing(d)
                }
            }
            0x8A | 0x8B => {
                if self.mod_rm(code, op, &p)? {
                    std::mem::swap(&mut op.reg, &mut op.rm);
                    let (rm, reg) = (bit(op.rm, bw), bit(op.reg, bw));
                    pairing(simple(by_size!(bw, mov_reg_reg), reg, rm))
                } else {
                    let mut d = simple(
                        by_size!(bw, mov_reg_mem),
                        address_registers(op),
                        bit(op.reg, bw),
                    );
                    d.cycles = clocks.load;
                    pairing(d)
                }
            }
            0x8C => {
                let register = self.mod_rm(code, op, &p)?;
                if op.reg > 5 {
                    return Some(self.leave_to_step());
                }
                if register {
                    alone(by_word!(w, mov_reg_seg), clocks.load)
                } else {
                    alone(Self::mov_mem_seg, clocks.load)
                }
            }
            0x8D => {
                if self.mod_rm(code, op, &p)? {
                    return Some(self.leave_to_step());
                }
                let reads = address_registers(op);
                pairing(simple(by_word!(w, lea), reads, 1 << op.reg))
            }
            // Segment registers
            0x07 | 0x17 | 0x1F => {
                op.reg = opcode >> 3;
                alone(by_word!(w, pop_seg), clocks.segment)
            }
            0x8E => {
                let register = self.mod_rm(code, op, &p)?;
                if op.reg > 5 || op.reg == 1 {
                    return Some(self.leave_to_step());
                }
                alone(
                    if register {
                        Self::mov_seg_reg
                    } else {
                        Self::mov_seg_mem
                    },
                    clocks.segment,
                )
            }
            0xC4 | 0xC5 => {
                if self.mod_rm(code, op, &p)? {
                    return Some(self.leave_to_step());
                }
                op.rm = if opcode == 0xC4 { 0 } else { 3 };
                alone(by_word!(w, load_far_pointer), clocks.segment + 1)
            }
            // Far transfers
            0x9A | 0xEA => {
                op.imm = code.get(w)?;
                op.disp = code.get(2)?;
                ending(alone(
                    if opcode == 0x9A {
                        by_word!(w, far_direct, _, true)
                    } else {
                        by_word!(w, far_direct, _, false)
                    },
                    clocks.far,
                ))
            }
            0xCA | 0xCB => {
                op.imm = if opcode == 0xCA { code.get(2)? } else { 0 };
                ending(alone(by_word!(w, far_ret), clocks.far))
            }
            0xCD => {
                code.u8()?;
                ending(alone(Self::interrupt, 0))
            }
            0xCF | 0x9D => self.by_step(true),
            0x8F => {
                if self.mod_rm(code, op, &p)? && op.reg == 0 {
                    alone(by_word!(w, pop_reg), clocks.pop)
                } else {
                    self.by_step(false)
                }
            }
            0x90 => simple(Self::nop, 0, 0),
            0x91..=0x97 => {
                op.reg = opcode & 7;
                op.rm = 0;
                alone(by_word!(w, xchg_reg), 3)
            }
            0x98 => alone(by_word!(w, cbw), 3),
            0x99 => alone(by_word!(w, cwd), 2),
            0x9B => alone(Self::wait, 3),
            0x9C => alone(by_word!(w, pushf), 4),
            0x9E => alone(Self::sahf, 2),
            0x9F => alone(Self::lahf, 2),
            0xA0..=0xA3 => {
                op.disp = code.get(if p.a32 { 4 } else { 2 })?;
                op.seg = p.segment.unwrap_or(3);
                op.reg = 0;
                let mut d = if opcode < 0xA2 {
                    simple(by_size!(bw, mov_reg_mem), 0, 1)
                } else {
                    simple(by_size!(bw, mov_mem_reg), 1, 0)
                };
                d.cycles = clocks.load;
                pairing(d)
            }
            0xA4..=0xA7 | 0xAA..=0xAF => {
                op.seg = p.segment.unwrap_or(3);
                let kind: u32 = match opcode & !1 {
                    0xA4 => 0,
                    0xAA => 1,
                    0xAC => 2,
                    0xA6 => 3,
                    _ => 4,
                };
                match p.repeat {
                    None => alone(strings!(kind, bw, p.a32, string), clocks.string),
                    Some(b) => {
                        op.rm = b & 1;
                        op.imm = clocks.rep[kind as usize];
                        alone(strings!(kind, bw, p.a32, repeat), 9)
                    }
                }
            }
            0xA8 | 0xA9 => {
                op.imm = code.get(bw)?;
                op.rm = 0;
                if bw == 4 {
                    op.index = FUSE_TEST_RI;
                }
                pairing(simple(by_size!(bw, alu_reg_imm, TEST), 1, 0))
            }
            0xB0..=0xB7 => {
                op.rm = opcode & 7;
                op.imm = code.get(1)?;
                pairing(simple(Self::mov_reg_imm::<1>, 0, bit(op.rm, 1)))
            }
            0xB8..=0xBF => {
                op.rm = opcode & 7;
                op.imm = code.get(w)?;
                pairing(simple(by_word!(w, mov_reg_imm), 0, 1 << op.rm))
            }
            0xC0 | 0xC1 | 0xD0..=0xD3 => {
                let register = self.mod_rm(code, op, &p)?;
                op.imm = match opcode {
                    0xC0 | 0xC1 => code.u8()? as u32 & 31,
                    _ => 1,
                };
                let kind = op.reg;
                let cycles = clocks.shift + if kind == 2 || kind == 3 { 7 } else { 0 };
                match (opcode & 0xFE == 0xD2, register) {
                    (false, true) if op.imm == 0 => simple(Self::nop, 0, 0),
                    // The memory is accessed all the same
                    (false, false) if op.imm == 0 => return Some(self.by_step(false)),
                    (false, true) => alone(shifts!(kind, bw, shift_reg_imm), cycles),
                    (false, false) => alone(shifts!(kind, bw, shift_mem_imm), cycles + 2),
                    (true, true) => alone(shifts!(kind, bw, shift_reg_cl), cycles + 3),
                    (true, false) => alone(shifts!(kind, bw, shift_mem_cl), cycles + 3),
                }
            }
            0xC2 | 0xC3 => {
                op.imm = if opcode == 0xC2 { code.get(2)? } else { 0 };
                ending(alone(by_word!(w, ret), clocks.ret))
            }
            0xC6 | 0xC7 => {
                let register = self.mod_rm(code, op, &p)?;
                op.imm = code.get(bw)?;
                if op.reg != 0 {
                    return Some(self.leave_to_step());
                }
                if register {
                    pairing(simple(by_size!(bw, mov_reg_imm), 0, bit(op.rm, bw)))
                } else {
                    let mut d = simple(by_size!(bw, mov_mem_imm), address_registers(op), 0);
                    d.cycles = clocks.store;
                    pairing(d)
                }
            }
            0xC8 => {
                op.imm = code.get(2)?;
                if code.u8()? & 31 != 0 {
                    return Some(self.by_step(false));
                }
                alone(by_word!(w, enter_frame), 11)
            }
            0xC9 => alone(by_word!(w, leave), clocks.leave),
            0xD4 | 0xD5 => {
                code.u8()?;
                self.by_step(false)
            }
            0x27 | 0x2F | 0x37 | 0x3F => self.by_step(false),
            0xD7 => {
                op.seg = p.segment.unwrap_or(3);
                op.mask = if p.a32 { u32::MAX } else { 0xFFFF };
                alone(Self::xlat, 4)
            }
            0xD8..=0xDF => {
                let modrm = *code.code.get(code.at)?;
                self.mod_rm(code, op, &p)?;
                self.decode_esc(opcode, modrm, op)
            }
            0xE0..=0xE3 => {
                let to = code.signed_byte()?;
                self.jump_target(op, code.at, to, &p, in_page);
                let handler: Handler<M> = match (opcode & 3, p.a32) {
                    (0, false) => Self::loop_cx::<0, 2>,
                    (1, false) => Self::loop_cx::<1, 2>,
                    (2, false) => Self::loop_cx::<2, 2>,
                    (_, false) => Self::loop_cx::<3, 2>,
                    (0, true) => Self::loop_cx::<0, 4>,
                    (1, true) => Self::loop_cx::<1, 4>,
                    (2, true) => Self::loop_cx::<2, 4>,
                    (_, true) => Self::loop_cx::<3, 4>,
                };
                ending(alone(handler, clocks.jcc + 4))
            }
            0xE8 | 0xE9 | 0xEB => {
                let to = if opcode == 0xEB {
                    code.signed_byte()?
                } else {
                    code.get(w)?
                };
                self.jump_target(op, code.at, to, &p, in_page);
                if opcode == 0xE8 {
                    ending(alone(by_word!(w, call), clocks.call))
                } else {
                    let mut d = ending(alone(Self::jmp, clocks.jmp));
                    d.pipe = Pipe::Second;
                    d
                }
            }
            0xF5 => alone(Self::carry_flag::<2>, 2),
            0xF6 | 0xF7 => {
                let register = self.mod_rm(code, op, &p)?;
                let size = bw.trailing_zeros() as usize;
                match op.reg {
                    0 | 1 => {
                        op.imm = code.get(bw)?;
                        if register {
                            if bw == 4 {
                                op.index = FUSE_TEST_RI;
                            }
                            let rm = bit(op.rm, bw);
                            pairing(simple(by_size!(bw, alu_reg_imm, TEST), rm, 0))
                        } else {
                            alone(by_size!(bw, alu_mem_imm, TEST), clocks.alu_load)
                        }
                    }
                    2 if register => alone(by_size!(bw, unary_reg, NOT), clocks.simple),
                    2 => alone(by_size!(bw, unary_mem, NOT), clocks.alu_store),
                    3 if register => alone(by_size!(bw, unary_reg, NEG), clocks.simple),
                    3 => alone(by_size!(bw, unary_mem, NEG), clocks.alu_store),
                    4 if register => alone(by_size!(bw, mul_reg, false), clocks.mul),
                    4 => alone(by_size!(bw, mul_mem, false), clocks.mul),
                    5 if register => alone(by_size!(bw, mul_reg, true), clocks.mul),
                    5 => alone(by_size!(bw, mul_mem, true), clocks.mul),
                    6 if register => alone(by_size!(bw, div_reg, false), clocks.div[size]),
                    6 => alone(by_size!(bw, div_mem, false), clocks.div[size]),
                    _ if register => alone(by_size!(bw, div_reg, true), clocks.div[size] + 5),
                    _ => alone(by_size!(bw, div_mem, true), clocks.div[size] + 5),
                }
            }
            // IN AL: the clock counts of `step`, also kept in `imm` so that the
            // handler knows when the instruction began
            0xE4 => {
                op.imm = code.u8()? as u32 | 10 << 16;
                alone(Self::in_byte::<false>, 10)
            }
            0xEC => {
                op.imm = 8 << 16;
                alone(Self::in_byte::<true>, 8)
            }
            0xF8 => alone(Self::carry_flag::<0>, 2),
            0xF9 => alone(Self::carry_flag::<1>, 2),
            0xFA => alone(Self::cli, 5),
            0xFB => alone(Self::sti, 5),
            0xFC => alone(Self::direction_flag::<false>, 2),
            0xFD => alone(Self::direction_flag::<true>, 2),
            0xFE | 0xFF => {
                let register = self.mod_rm(code, op, &p)?;
                let rm = bit(op.rm, bw);
                match op.reg {
                    0 if register => pairing(simple(by_size!(bw, unary_reg, INC), rm, rm)),
                    0 => alone(by_size!(bw, unary_mem, INC), clocks.alu_store),
                    1 if register => pairing(simple(by_size!(bw, unary_reg, DEC), rm, rm)),
                    1 => alone(by_size!(bw, unary_mem, DEC), clocks.alu_store),
                    _ if bw == 1 => self.leave_to_step(),
                    2 if register => ending(alone(by_word!(w, call_reg), clocks.call + 1)),
                    2 => ending(alone(by_word!(w, call_mem), clocks.call + 2)),
                    4 if register => ending(alone(by_word!(w, jmp_reg), clocks.jmp + 1)),
                    4 => ending(alone(by_word!(w, jmp_mem), clocks.jmp + 2)),
                    6 if register => alone(by_word!(w, push_reg), clocks.push),
                    6 => alone(by_word!(w, push_mem), clocks.push + 1),
                    3 if !register => {
                        ending(alone(by_word!(w, far_indirect, _, true), clocks.far + 2))
                    }
                    5 if !register => {
                        ending(alone(by_word!(w, far_indirect, _, false), clocks.far + 2))
                    }
                    _ => self.leave_to_step(),
                }
            }
            0x0F => return self.decode_0f(code, op, &p, clocks, in_page),
            // Software interrupts, other port I/O, HLT, LOCK and undefined opcodes
            _ => self.leave_to_step(),
        })
    }

    fn decode_0f(
        &self,
        code: &mut Reader,
        op: &mut Op,
        p: &Prefixes,
        clocks: &Clocks,
        in_page: usize,
    ) -> Option<Decoded<M>> {
        let w = p.w;
        let opcode = code.u8()?;
        let bw = if opcode & 1 == 0 { 1 } else { w };
        let alone = |handler: Handler<M>, cycles: u16| Decoded {
            handler,
            cycles,
            pipe: Pipe::Alone,
            reads: 0,
            writes: 0,
            ends: false,
        };
        let sse = self.model.supports_sse_instructions();
        Some(match opcode {
            _ if sse && Self::is_sse_opcode(opcode) => {
                return self.decode_sse_operands(opcode, false, code, op, p);
            }
            // What the Pentium III adds to MMX
            _ if sse && Self::is_new_mmx_opcode(opcode) => {
                let register = self.mod_rm(code, op, p)?;
                if matches!(opcode, 0x70 | 0xC4 | 0xC5) {
                    code.u8()?;
                }
                if mmx::is_new_operation(opcode) {
                    alone(Self::mmx_handler(opcode, register), 1)
                } else {
                    self.by_step(false)
                }
            }
            // PREFETCH, and instructions that do nothing
            0x18..=0x1F if self.model.supports_p6_instructions() => {
                self.mod_rm(code, op, p)?;
                alone(Self::nop, 1)
            }
            0x80..=0x8F => {
                let to = code.get(w)?;
                self.jump_target(op, code.at, to, p, in_page);
                self.conditional(op, opcode, clocks)
            }
            // CMOVcc
            0x40..=0x4F if self.model.supports_p6_instructions() => {
                let handler: Handler<M> = match (self.mod_rm(code, op, p)?, w) {
                    (true, 2) => conditions!(opcode, move_reg_if, 2),
                    (true, _) => conditions!(opcode, move_reg_if, 4),
                    (false, 2) => conditions!(opcode, move_mem_if, 2),
                    (false, _) => conditions!(opcode, move_mem_if, 4),
                };
                alone(handler, clocks.simple)
            }
            // FXSAVE, FXRSTOR, LDMXCSR, STMXCSR and SFENCE
            0xAE if self.model.supports_p6_instructions() => {
                self.mod_rm(code, op, p)?;
                self.by_step(false)
            }
            0x90..=0x9F => {
                let register = self.mod_rm(code, op, p)?;
                alone(
                    if register {
                        conditions!(opcode, set_reg_if)
                    } else {
                        conditions!(opcode, set_mem_if)
                    },
                    clocks.simple,
                )
            }
            0xA0 | 0xA8 => {
                op.reg = 4 + (opcode >> 3 & 1);
                alone(by_word!(w, push_seg), clocks.push)
            }
            0xA1 | 0xA9 => {
                op.reg = 4 + (opcode >> 3 & 1);
                alone(by_word!(w, pop_seg), clocks.segment)
            }
            0xB2 | 0xB4 | 0xB5 => {
                if self.mod_rm(code, op, p)? {
                    return Some(self.leave_to_step());
                }
                op.rm = opcode & 7;
                alone(by_word!(w, load_far_pointer), clocks.segment + 1)
            }
            0xA3 | 0xAB | 0xB3 | 0xBB => {
                let register = self.mod_rm(code, op, p)?;
                let kind = opcode >> 3 & 3;
                alone(
                    if register {
                        bits!(kind, w, bit_reg_reg)
                    } else {
                        bits!(kind, w, bit_mem_reg)
                    },
                    clocks.bit,
                )
            }
            0xBA => {
                let register = self.mod_rm(code, op, p)?;
                op.imm = code.u8()? as u32;
                if op.reg < 4 {
                    return Some(self.leave_to_step());
                }
                let kind = op.reg & 3;
                alone(
                    if register {
                        bits!(kind, w, bit_reg_imm)
                    } else {
                        bits!(kind, w, bit_mem_imm)
                    },
                    clocks.bit,
                )
            }
            0xA4 | 0xA5 | 0xAC | 0xAD => {
                let register = self.mod_rm(code, op, p)?;
                op.imm = if opcode & 1 == 0 {
                    code.u8()? as u32 & 31
                } else {
                    32
                };
                if !register || w == 2 {
                    return Some(self.by_step(false));
                }
                alone(
                    if opcode < 0xA8 {
                        Self::shift_double::<false>
                    } else {
                        Self::shift_double::<true>
                    },
                    4,
                )
            }
            0xAF => alone(
                if self.mod_rm(code, op, p)? {
                    by_word!(w, imul_reg_reg)
                } else {
                    by_word!(w, imul_reg_mem)
                },
                clocks.mul,
            ),
            0xB6 | 0xB7 | 0xBE | 0xBF => {
                let register = self.mod_rm(code, op, p)?;
                let handler: Handler<M> = match (opcode, register, w) {
                    (0xB6, true, 2) => Self::extend_reg::<false, 1, 2>,
                    (0xB6, true, _) => Self::extend_reg::<false, 1, 4>,
                    (0xB6, false, 2) => Self::extend_mem::<false, 1, 2>,
                    (0xB6, false, _) => Self::extend_mem::<false, 1, 4>,
                    (0xB7, true, 2) => Self::extend_reg::<false, 2, 2>,
                    (0xB7, true, _) => Self::extend_reg::<false, 2, 4>,
                    (0xB7, false, 2) => Self::extend_mem::<false, 2, 2>,
                    (0xB7, false, _) => Self::extend_mem::<false, 2, 4>,
                    (0xBE, true, 2) => Self::extend_reg::<true, 1, 2>,
                    (0xBE, true, _) => Self::extend_reg::<true, 1, 4>,
                    (0xBE, false, 2) => Self::extend_mem::<true, 1, 2>,
                    (0xBE, false, _) => Self::extend_mem::<true, 1, 4>,
                    (_, true, 2) => Self::extend_reg::<true, 2, 2>,
                    (_, true, _) => Self::extend_reg::<true, 2, 4>,
                    (_, false, 2) => Self::extend_mem::<true, 2, 2>,
                    (_, false, _) => Self::extend_mem::<true, 2, 4>,
                };
                alone(handler, clocks.extend)
            }
            0xBC | 0xBD => {
                let register = self.mod_rm(code, op, p)?;
                let handler: Handler<M> = match (opcode & 1, register) {
                    (0, true) => by_word!(w, scan_reg, false),
                    (0, false) => by_word!(w, scan_mem, false),
                    (_, true) => by_word!(w, scan_reg, true),
                    (_, false) => by_word!(w, scan_mem, true),
                };
                alone(handler, clocks.scan)
            }
            // CMPXCHG and XADD
            0xB0 | 0xB1 | 0xC0 | 0xC1 if self.model.supports_80486_instructions() => {
                let _ = bw;
                self.mod_rm(code, op, p)?;
                self.by_step(false)
            }
            0xC8..=0xCF if self.model.supports_80486_instructions() && w == 4 => {
                op.rm = opcode & 7;
                alone(Self::bswap, 1)
            }
            0x77 if self.model.supports_mmx_instructions() => alone(Self::emms, 1),
            // PREFETCH, FEMMS and 3DNow!
            0x0D if self.model.supports_3dnow_instructions() => match self.mod_rm(code, op, p)? {
                true => self.by_step(false),
                false => alone(Self::nop, 1),
            },
            0x0E if self.model.supports_3dnow_instructions() => alone(Self::emms, 1),
            0x0F if self.model.supports_3dnow_instructions() => {
                let register = self.mod_rm(code, op, p)?;
                match Self::now_handler(code.u8()?, register) {
                    Some(handler) => alone(handler, 1),
                    None => self.by_step(false),
                }
            }
            0x71..=0x73 if self.model.supports_mmx_instructions() => {
                let register = self.mod_rm(code, op, p)?;
                op.imm = code.u8()? as u32;
                match Self::mmx_shift(opcode, op.reg) {
                    Some(handler) if register => alone(handler, 1),
                    _ => self.by_step(false),
                }
            }
            _ if self.model.supports_mmx_instructions() && Self::is_mmx_opcode(opcode) => {
                let register = self.mod_rm(code, op, p)?;
                alone(Self::mmx_handler(opcode, register), 1)
            }
            _ => self.leave_to_step(),
        })
    }

    fn decode_sse_operands(
        &self,
        opcode: u8,
        scalar: bool,
        code: &mut Reader,
        op: &mut Op,
        p: &Prefixes,
    ) -> Option<Decoded<M>> {
        let register = self.mod_rm(code, op, p)?;
        if matches!(opcode, 0xC2 | 0xC6) {
            op.imm = code.u8()? as u32;
        }
        Some(self.decode_sse(opcode, scalar, register))
    }

    /// The caller of `run` has to execute it
    fn leave_to_step(&self) -> Decoded<M> {
        Decoded {
            handler: Self::other,
            cycles: 0,
            pipe: Pipe::Alone,
            reads: 0,
            writes: 0,
            ends: true,
        }
    }

    /// An instruction that does not pair
    pub(super) fn by_handler(&self, handler: Handler<M>, cycles: u16) -> Decoded<M> {
        Decoded {
            handler,
            cycles,
            pipe: Pipe::Alone,
            reads: 0,
            writes: 0,
            ends: false,
        }
    }

    /// `step` executes it as part of the block; `ends` if it can change
    /// segments, modes or the instruction pointer
    pub(super) fn by_step(&self, ends: bool) -> Decoded<M> {
        Decoded {
            handler: if ends { Self::slow } else { Self::slow_inline },
            cycles: 0,
            pipe: Pipe::Alone,
            reads: 0,
            writes: 0,
            ends,
        }
    }

    /// Fill in a jump by `to` bytes from offset `next` in the block
    fn jump_target(&self, op: &mut Op, next: usize, to: u32, p: &Prefixes, in_page: usize) {
        op.imm = (next as u32).wrapping_add(to);
        op.mask = if p.w == 4 { u32::MAX } else { 0xFFFF };
        let same_page = |offset: u32| (offset.wrapping_add(in_page as u32) as usize) < PAGE_SIZE;
        op.reg = if same_page(op.imm) { 1 } else { 2 };
        op.scale = if same_page(next as u32) { 0 } else { 2 };
    }

    fn conditional(&self, op: &mut Op, opcode: u8, clocks: &Clocks) -> Decoded<M> {
        op.rm = opcode & 15;
        op.base = JCC_MARK;
        Decoded {
            handler: conditions!(opcode, jcc),
            cycles: clocks.jcc,
            pipe: Pipe::Second,
            reads: 0,
            writes: 0,
            ends: true,
        }
    }

    /// Read ModR/M, SIB and displacement. Returns whether the operand is a
    /// register.
    fn mod_rm(&self, code: &mut Reader, op: &mut Op, p: &Prefixes) -> Option<bool> {
        let b = code.u8()?;
        let (kind, rm) = (b >> 6, b & 7);
        op.reg = b >> 3 & 7;
        op.rm = rm;
        if kind == 3 {
            return Some(true);
        }
        let mut stack = false;
        if p.a32 {
            let mut base = rm;
            if rm == 4 {
                let sib = code.u8()?;
                base = sib & 7;
                op.scale = sib >> 6;
                op.index = sib >> 3 & 7;
                if op.index == 4 {
                    if op.scale != 0 && self.model == CpuModel::Intel80386 {
                        // See `missing_index`
                        return None;
                    }
                    op.index = ZERO;
                    op.scale = 0;
                }
            }
            if base == 5 && kind == 0 {
                op.disp = code.get(4)?;
            } else {
                op.base = base;
                stack = base == 4 || base == 5;
            }
        } else {
            op.mask = 0xFFFF;
            if rm == 6 && kind == 0 {
                op.disp = code.get(2)?;
            } else {
                // BX+SI, BX+DI, BP+SI, BP+DI, SI, DI, BP, BX
                op.base = [3, 3, 5, 5, 6, 7, 5, 3][rm as usize];
                op.index = [6, 7, 6, 7, ZERO, ZERO, ZERO, ZERO][rm as usize];
                stack = op.base == 5;
            }
        }
        match kind {
            1 => op.disp = code.signed_byte()?,
            2 => op.disp = code.get(if p.a32 { 4 } else { 2 })?,
            _ => {}
        }
        op.seg = p.segment.unwrap_or(if stack { 2 } else { 3 });
        Some(false)
    }
}

fn ending<M: Memory8086>(d: Decoded<M>) -> Decoded<M> {
    Decoded { ends: true, ..d }
}

/// Marks in `Op` for joining instructions; no handler looks at them there
const JCC_MARK: u8 = 15;
const FUSE_CMP_RR: u8 = 9;
const FUSE_CMP_RI: u8 = 10;
const FUSE_TEST_RR: u8 = 11;
const FUSE_TEST_RI: u8 = 12;

/// The bit of the register that operand `n` of `w` bytes is part of
fn bit(n: u8, w: u32) -> u8 {
    if w == 1 {
        1 << (n & 3)
    } else {
        1 << n
    }
}

fn address_registers(op: &Op) -> u8 {
    let bit = |n: u8| if n < 8 { 1 << n } else { 0 };
    bit(op.base) | bit(op.index)
}
