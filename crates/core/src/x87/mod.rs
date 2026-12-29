//! x87 floating point unit (Intel 387, 486DX, Pentium and Pentium II).
//!
//! [`X87`] has the register stack, the control, status and tag words and all
//! instructions. It knows nothing of the processor that it sits in: the
//! processor decodes the operand address, moves the bytes and asks
//! [`X87::exception_pending`] before the instructions that wait.
//!
//! An ESC instruction with a register operand goes to
//! [`X87::execute_register`]. For a memory operand, [`X87::memory_access`]
//! tells how many bytes it moves and in which direction; then
//! [`X87::load`] or [`X87::store`] carries it out. The FPU has already
//! changed when `store` returns, so a processor whose write can fault keeps a
//! copy.
//!
//! These functions calculate with integers. The ones in `host.rs` do the most
//! common instructions with the host's own floating point when that gives the
//! same result and exceptions, and decline otherwise.
//!
//! References: Intel387 DX User's Manual (1989); Intel 64 and IA-32 SDM
//! volume 1, chapter 8, and volume 2 (instruction set); Pentium Processor
//! Family Developer's Manual, volume 3, chapter 6.

mod f80;
pub mod host;
mod p6;
mod wide;

pub use f80::{Class, Ctx, Rounding, F80};
pub use p6::P6Outcome;

use f80::*;
use std::cmp::Ordering;

/// Status word: condition codes
const C0: u16 = 0x0100;
const C1: u16 = 0x0200;
const C2: u16 = 0x0400;
const C3: u16 = 0x4000;
/// Status word: stack fault
const SF: u16 = 0x0040;
/// Status word: an unmasked exception is waiting (ES and its copy B)
const ES: u16 = 0x8080;

/// Exceptions that stop an instruction before it stores its result
const EX_BEFORE: u16 = EX_INVALID | EX_DENORMAL | EX_ZERO_DIVIDE;

/// How the state is laid out in memory by FSTENV and FSAVE
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// 32-bit operand size
    pub op32: bool,
    /// Protected mode (not real or virtual-8086 mode)
    pub protected: bool,
}

/// What an ESC instruction does with its memory operand
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Load(u32),
    Store(u32),
    /// Undefined opcode
    Invalid,
}

/// What a register form asks of the processor
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// FNSTSW AX
    StatusToAx(u16),
    Invalid,
}

/// The largest memory operand: FSAVE with 32-bit operand size
pub const MAX_OPERAND: usize = 108;

/// The floating point unit
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct X87 {
    /// Registers by their physical number, those that are not in `doubles`
    regs: [F80; 8],
    /// Registers with a zero or a normal number of double precision
    #[serde(with = "crate::serde_state::f64_bits")]
    doubles: [f64; 8],
    /// Bit n: physical register n is in `doubles`
    is_double: u8,
    /// Bit n: physical register n holds something
    used: u8,
    control: u16,
    /// Status word without TOP. C1 is clear while `rounded` has it.
    status: u16,
    /// The operation that C1 comes from
    rounded: host::Rounded,
    top: u8,
    /// Address and opcode of the last instruction that was not a control
    /// instruction, and the address of its operand
    opcode: u16,
    code: (u16, u32),
    data: (u16, u32),
}

impl Default for X87 {
    fn default() -> Self {
        Self::new()
    }
}

/// Settings for the arithmetic by the control word
fn context(control: u16) -> Ctx {
    let mut ctx = Ctx::new(
        rounding(control),
        match control >> 8 & 3 {
            0 => 24,
            2 => 53,
            _ => 64,
        },
    );
    ctx.unmasked = !control & 0x3F;
    ctx
}

fn rounding(control: u16) -> Rounding {
    match control >> 10 & 3 {
        0 => Rounding::NearestEven,
        1 => Rounding::Down,
        2 => Rounding::Up,
        _ => Rounding::Zero,
    }
}

impl X87 {
    /// An FPU after reset. The registers are empty.
    pub fn new() -> Self {
        Self {
            regs: [F80::ZERO; 8],
            doubles: [0.0; 8],
            is_double: 0,
            used: 0,
            control: 0x037F,
            status: 0,
            rounded: host::Rounded::NONE,
            top: 0,
            opcode: 0,
            code: (0, 0),
            data: (0, 0),
        }
    }

    /// FNINIT
    pub fn init(&mut self) {
        *self = Self {
            regs: self.regs,
            doubles: self.doubles,
            is_double: self.is_double,
            ..Self::new()
        };
    }

    pub fn control_word(&self) -> u16 {
        self.control
    }

    pub fn status_word(&self) -> u16 {
        self.status | self.rounded.c1() | (self.top as u16) << 11
    }

    /// Tag word: two bits for each physical register
    pub fn tag_word(&self) -> u16 {
        (0..8).fold(0, |tags, i| {
            let tag = if self.used & 1 << i == 0 {
                3
            } else {
                match self.register(i).class() {
                    Class::Normal => 0,
                    Class::Zero => 1,
                    _ => 2,
                }
            };
            tags | tag << (2 * i)
        })
    }

    /// Register `ST(i)`, or `None` when it is empty
    pub fn st(&self, i: u8) -> Option<F80> {
        let n = (self.top + i) & 7;
        (self.used & 1 << n != 0).then(|| self.register(n as usize))
    }

    /// An unmasked exception is waiting for the next instruction that waits
    #[inline]
    pub fn exception_pending(&self) -> bool {
        self.status & ES != 0
    }

    /// Remember the address of an instruction for its exception handler
    #[inline]
    pub fn note_instruction(&mut self, opcode: u16, code: (u16, u32)) {
        self.opcode = opcode & 0x7FF;
        self.code = code;
    }

    /// Remember the address of a memory operand
    #[inline]
    pub fn note_operand(&mut self, data: (u16, u32)) {
        self.data = data;
    }

    /// MMX register `i`: the significand of a physical register
    #[inline]
    pub fn mmx(&self, i: u8) -> u64 {
        self.register(i as usize & 7).m
    }

    /// Write an MMX register. The exponent becomes all ones.
    #[inline]
    pub fn set_mmx(&mut self, i: u8, value: u64) {
        self.set_register(i as usize & 7, F80::from_bits(0xFFFF, value));
    }

    /// Every MMX instruction but EMMS marks all registers as used and makes
    /// register 0 the top of the stack
    #[inline]
    pub fn start_mmx(&mut self) {
        self.top = 0;
        self.used = 0xFF;
    }

    /// EMMS: all registers are empty
    pub fn end_mmx(&mut self) {
        self.used = 0;
    }

    /// Whether the opcode is one of the instructions that run although an
    /// exception is waiting (FNINIT, FNCLEX, FNSTSW, FNSTCW, FNSTENV, FNSAVE
    /// and the 287 leftovers)
    pub fn is_no_wait(opcode: u8, modrm: u8) -> bool {
        let reg = modrm >> 3 & 7;
        if modrm >= 0xC0 {
            matches!((opcode, modrm), (0xDB, 0xE0..=0xE4) | (0xDF, 0xE0))
        } else {
            matches!((opcode, reg), (0xD9, 6 | 7) | (0xDD, 6 | 7))
        }
    }

    /// Whether the instruction leaves the instruction and operand pointers
    /// alone
    pub fn is_control(opcode: u8, modrm: u8) -> bool {
        let reg = modrm >> 3 & 7;
        Self::is_no_wait(opcode, modrm)
            || modrm < 0xC0 && matches!((opcode, reg), (0xD9, 4 | 5) | (0xDD, 4))
    }

    fn ctx(&self) -> Ctx {
        context(self.control)
    }

    fn rounding(&self) -> Rounding {
        rounding(self.control)
    }

    /// Set ES from the exceptions and their masks
    fn update_summary(&mut self) {
        if self.status & !self.control & 0x3F != 0 {
            self.status |= ES;
        } else {
            self.status &= !ES;
        }
    }

    /// Record the exceptions of an operation. Returns whether its result is
    /// to be stored.
    #[inline]
    fn finish(&mut self, ctx: &Ctx) -> bool {
        self.clear_c1();
        let mut flags = ctx.flags;
        let stop = flags & EX_BEFORE & ctx.unmasked;
        if stop != 0 {
            flags &= EX_BEFORE;
        } else if ctx.rounded_up {
            self.status |= C1;
        }
        self.status |= flags;
        if flags & ctx.unmasked != 0 {
            self.status |= ES;
        }
        stop == 0
    }

    /// Record a stack overflow or underflow. Returns whether the masked
    /// response, storing the indefinite NaN, applies.
    #[cold]
    fn stack_fault(&mut self, overflow: bool) -> bool {
        self.clear_c1();
        self.status |= EX_INVALID | SF | if overflow { C1 } else { 0 };
        self.update_summary();
        self.control & EX_INVALID != 0
    }

    /// Physical register `n`
    #[inline]
    fn register(&self, n: usize) -> F80 {
        if self.is_double & 1 << n != 0 {
            f80::from_normal_f64(self.doubles[n])
        } else {
            self.regs[n]
        }
    }

    #[inline]
    fn set_register(&mut self, n: usize, v: F80) {
        self.regs[n] = v;
        self.is_double &= !(1 << n);
    }

    #[inline]
    fn clear_c1(&mut self) {
        self.status &= !C1;
        self.rounded = host::Rounded::NONE;
    }

    #[inline]
    fn physical(&self, i: u8) -> usize {
        ((self.top + i) & 7) as usize
    }

    #[inline]
    fn empty(&self, i: u8) -> bool {
        self.used & 1 << self.physical(i) == 0
    }

    #[inline]
    fn get(&self, i: u8) -> F80 {
        self.register(self.physical(i))
    }

    #[inline]
    fn set(&mut self, i: u8, v: F80) {
        let n = self.physical(i);
        self.set_register(n, v);
        self.used |= 1 << n;
    }

    #[inline]
    fn pop(&mut self) {
        self.used &= !(1 << self.top);
        self.top = (self.top + 1) & 7;
    }

    /// Push a value after checking that there is room for it
    fn push(&mut self, v: F80) {
        let v = if self.empty(7) {
            v
        } else if self.stack_fault(true) {
            F80::INDEFINITE
        } else {
            return;
        };
        self.top = (self.top + 7) & 7;
        self.set(0, v);
    }

    /// Run `f` on ST(0) and replace it
    fn unary(&mut self, f: impl FnOnce(&mut Ctx, F80) -> F80) {
        if self.empty(0) {
            if self.stack_fault(false) {
                self.set(0, F80::INDEFINITE);
            }
            return;
        }
        let mut ctx = self.ctx();
        let r = f(&mut ctx, self.get(0));
        if self.finish(&ctx) {
            self.set(0, r);
        }
    }

    /// The eight operations of the arithmetic opcodes on `ST(0)` and an
    /// operand, storing in `ST(dest)`. Returns false when the instruction
    /// stopped, so that nothing is popped.
    #[inline]
    fn arithmetic(&mut self, op: u8, operand: F80, mut ctx: Ctx, dest: u8) -> bool {
        let a = self.get(0);
        let c = &mut ctx;
        let r = match op {
            0 => add(c, a, operand),
            1 => mul(c, a, operand),
            4 => sub(c, a, operand),
            5 => sub(c, operand, a),
            6 => div(c, a, operand),
            _ => div(c, operand, a),
        };
        let store = self.finish(&ctx);
        if store {
            self.set(dest, r);
        }
        store
    }

    fn set_condition(&mut self, order: Option<Ordering>) {
        self.clear_c1();
        self.status &= !(C0 | C2 | C3);
        self.status |= match order {
            Some(Ordering::Greater) => 0,
            Some(Ordering::Less) => C0,
            Some(Ordering::Equal) => C3,
            None => C0 | C2 | C3,
        };
    }

    /// Compare ST(0) with an operand; false when the instruction stopped
    fn compare_with(&mut self, operand: F80, mut ctx: Ctx, quiet: bool) -> bool {
        let order = compare(&mut ctx, self.get(0), operand, quiet);
        let go_on = self.finish(&ctx);
        self.set_condition(order);
        go_on
    }

    /// A comparison with an empty register
    fn compare_underflow(&mut self) -> bool {
        let go_on = self.stack_fault(false);
        self.set_condition(None);
        go_on
    }

    /// What an ESC instruction with a memory operand moves
    #[inline]
    pub fn memory_access(opcode: u8, modrm: u8, layout: Layout) -> Access {
        use Access::*;
        let reg = modrm >> 3 & 7;
        let (env, state) = if layout.op32 { (28, 108) } else { (14, 94) };
        match (opcode, reg) {
            (0xD8 | 0xDA, _) => Load(4),
            (0xDC, _) => Load(8),
            (0xDE, _) => Load(2),
            (0xD9, 0) | (0xDB, 0) => Load(4),
            (0xD9, 2 | 3) | (0xDB, 2 | 3) => Store(4),
            (0xD9, 4) => Load(env),
            (0xD9, 5) => Load(2),
            (0xD9, 6) => Store(env),
            (0xD9, 7) | (0xDD, 7) => Store(2),
            (0xDB, 5) => Load(10),
            (0xDB, 7) => Store(10),
            (0xDD, 0) => Load(8),
            (0xDD, 2 | 3) => Store(8),
            (0xDD, 4) => Load(state),
            (0xDD, 6) => Store(state),
            (0xDF, 0) => Load(2),
            (0xDF, 2 | 3) => Store(2),
            (0xDF, 4) => Load(10),
            (0xDF, 5) => Load(8),
            (0xDF, 6) => Store(10),
            (0xDF, 7) => Store(8),
            _ => Invalid,
        }
    }

    /// Execute an instruction that reads memory. `data` has at least the
    /// bytes that [`X87::memory_access`] asked for.
    pub fn load(&mut self, opcode: u8, modrm: u8, data: &[u8], layout: Layout) {
        let reg = modrm >> 3 & 7;
        let word = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]);
        let dword = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().expect("4 bytes"));
        let qword = || u64::from_le_bytes(data[..8].try_into().expect("8 bytes"));
        match (opcode, reg) {
            (0xD9, 4) => self.load_environment(data, layout),
            (0xD9, 5) => {
                self.control = word(0) | 0x40;
                self.update_summary();
            }
            (0xDD, 4) => {
                self.load_environment(data, layout);
                let start = if layout.op32 { 28 } else { 14 };
                for i in 0..8 {
                    let at = start + 10 * i;
                    let m = u64::from_le_bytes(data[at..at + 8].try_into().expect("8 bytes"));
                    let n = self.physical(i as u8);
                    self.set_register(n, F80::from_bits(word(at + 8), m));
                }
            }
            _ => {
                let mut ctx = self.ctx();
                let v = match opcode {
                    0xD8 | 0xD9 => from_f32(&mut ctx, dword(0)),
                    0xDC | 0xDD => from_f64(&mut ctx, qword()),
                    0xDA => from_int(dword(0) as i32 as i64),
                    0xDE => from_int(word(0) as i16 as i64),
                    0xDB if reg == 0 => from_int(dword(0) as i32 as i64),
                    0xDB => F80::from_bits(word(8), qword()),
                    _ => match reg {
                        0 => from_int(word(0) as i16 as i64),
                        4 => from_bcd(data[..10].try_into().expect("10 bytes")),
                        _ => from_int(qword() as i64),
                    },
                };
                if opcode & 1 != 0 {
                    if self.empty(7) && !self.finish(&ctx) {
                        return;
                    }
                    return self.push(v);
                }
                if self.empty(0) {
                    if matches!(reg, 2 | 3) {
                        if self.compare_underflow() && reg == 3 {
                            self.pop();
                        }
                    } else if self.stack_fault(false) {
                        self.set(0, F80::INDEFINITE);
                    }
                    return;
                }
                match reg {
                    2 | 3 => {
                        if self.compare_with(v, ctx, false) && reg == 3 {
                            self.pop();
                        }
                    }
                    _ => {
                        self.arithmetic(reg, v, ctx, 0);
                    }
                }
            }
        }
    }

    /// Execute an instruction that writes memory. Returns whether the bytes
    /// are to be written: an unmasked exception prevents it.
    pub fn store(
        &mut self,
        opcode: u8,
        modrm: u8,
        out: &mut [u8; MAX_OPERAND],
        layout: Layout,
    ) -> bool {
        let reg = modrm >> 3 & 7;
        match (opcode, reg) {
            (0xD9, 6) => {
                self.store_environment(out, layout);
                self.control |= 0x3F;
                self.update_summary();
                return true;
            }
            (0xD9, 7) => {
                out[..2].copy_from_slice(&self.control.to_le_bytes());
                return true;
            }
            (0xDD, 7) => {
                out[..2].copy_from_slice(&self.status_word().to_le_bytes());
                return true;
            }
            (0xDD, 6) => {
                self.store_environment(out, layout);
                let start = if layout.op32 { 28 } else { 14 };
                for i in 0..8 {
                    let at = start + 10 * i;
                    let v = self.get(i as u8);
                    out[at..at + 8].copy_from_slice(&v.m.to_le_bytes());
                    out[at + 8..at + 10].copy_from_slice(&v.se.to_le_bytes());
                }
                self.init();
                return true;
            }
            _ => {}
        }
        let mut ctx = self.ctx();
        let v = if self.empty(0) {
            if !self.stack_fault(false) {
                return false;
            }
            F80::INDEFINITE
        } else {
            self.get(0)
        };
        let faulted = self.empty(0);
        let c = &mut ctx;
        match (opcode, reg) {
            (0xD9, _) => out[..4].copy_from_slice(&to_f32(c, v).to_le_bytes()),
            (0xDD, _) => out[..8].copy_from_slice(&to_f64(c, v).to_le_bytes()),
            (0xDB, 2 | 3) => out[..4].copy_from_slice(&(to_int(c, v, 32) as i32).to_le_bytes()),
            (0xDF, 2 | 3) => out[..2].copy_from_slice(&(to_int(c, v, 16) as i16).to_le_bytes()),
            (0xDF, 7) => out[..8].copy_from_slice(&to_int(c, v, 64).to_le_bytes()),
            (0xDF, _) => out[..10].copy_from_slice(&to_bcd(c, v)),
            _ => {
                out[..8].copy_from_slice(&v.m.to_le_bytes());
                out[8..10].copy_from_slice(&v.se.to_le_bytes());
            }
        }
        if !faulted {
            // Overflow and underflow store nothing either when unmasked
            let stopped = ctx.flags & ctx.unmasked & (EX_OVERFLOW | EX_UNDERFLOW) != 0;
            if !self.finish(&ctx) || stopped {
                return false;
            }
        }
        if reg != 2 {
            self.pop();
        }
        true
    }

    fn store_environment(&self, out: &mut [u8; MAX_OPERAND], layout: Layout) {
        let words = [self.control, self.status_word(), self.tag_word()];
        let (cs, ip) = self.code;
        let (ds, dp) = self.data;
        let opcode = self.opcode as u32;
        // Real mode has linear addresses
        let linear = |(s, o): (u16, u32)| ((s as u32) << 4).wrapping_add(o);
        let (code, data) = (linear(self.code), linear(self.data));
        if layout.op32 {
            let pointers = if layout.protected {
                [ip, cs as u32 | opcode << 16, dp, ds as u32 | 0xFFFF_0000]
            } else {
                [
                    code & 0xFFFF,
                    (code >> 16) << 12 | opcode,
                    data & 0xFFFF,
                    (data >> 16) << 12,
                ]
            };
            for (i, w) in words.into_iter().enumerate() {
                out[4 * i..4 * i + 4].copy_from_slice(&(w as u32 | 0xFFFF_0000).to_le_bytes());
            }
            for (i, p) in pointers.into_iter().enumerate() {
                out[12 + 4 * i..16 + 4 * i].copy_from_slice(&p.to_le_bytes());
            }
        } else {
            let pointers = if layout.protected {
                [ip as u16, cs, dp as u16, ds]
            } else {
                [
                    code as u16,
                    (code >> 16 << 12) as u16 | opcode as u16,
                    data as u16,
                    (data >> 16 << 12) as u16,
                ]
            };
            for (i, w) in words.into_iter().chain(pointers).enumerate() {
                out[2 * i..2 * i + 2].copy_from_slice(&w.to_le_bytes());
            }
        }
    }

    fn load_environment(&mut self, data: &[u8], layout: Layout) {
        let field = |i: usize| -> u32 {
            if layout.op32 {
                u32::from_le_bytes(data[4 * i..4 * i + 4].try_into().expect("4 bytes"))
            } else {
                u16::from_le_bytes([data[2 * i], data[2 * i + 1]]) as u32
            }
        };
        self.control = field(0) as u16 | 0x40;
        let status = field(1) as u16;
        self.status = status & !0x3800;
        self.rounded = host::Rounded::NONE;
        self.top = (status >> 11 & 7) as u8;
        self.used = (0..8).fold(0, |used, i| {
            used | ((field(2) >> (2 * i) & 3 != 3) as u8) << i
        });
        let (a, b, c, d) = (field(3), field(4), field(5), field(6));
        if layout.protected {
            self.code = (b as u16, a);
            self.data = (d as u16, c);
            if layout.op32 {
                self.opcode = (b >> 16) as u16 & 0x7FF;
            }
        } else {
            let high = |v: u32| (v >> 12) << 16;
            self.code = (0, (a & 0xFFFF) | high(b));
            self.data = (0, (c & 0xFFFF) | high(d));
            self.opcode = b as u16 & 0x7FF;
        }
        self.update_summary();
    }

    /// Execute an instruction with register operands (`modrm` from C0h)
    pub fn execute_register(&mut self, opcode: u8, modrm: u8) -> Outcome {
        let (reg, i) = (modrm >> 3 & 7, modrm & 7);
        match (opcode, reg) {
            // FCOM and FCOMP, with their aliases
            (0xD8 | 0xDC, 2 | 3) | (0xDE, 2) => {
                self.compare_register(i, (reg == 3 || opcode == 0xDE) as u8, false)
            }
            (0xD8 | 0xDC | 0xDE, _) if opcode != 0xDE || reg != 3 => {
                let dest = if opcode == 0xD8 { 0 } else { i };
                let done = if self.empty(0) || self.empty(i) {
                    let masked = self.stack_fault(false);
                    if masked {
                        self.set(dest, F80::INDEFINITE);
                    }
                    masked
                } else {
                    self.arithmetic(reg, self.get(i), self.ctx(), dest)
                };
                if done && opcode == 0xDE {
                    self.pop();
                }
            }
            // FCOMPP
            (0xDE, _) if i == 1 => self.compare_register(1, 2, false),
            // FLD ST(i)
            (0xD9, 0) => {
                if self.empty(i) {
                    if self.stack_fault(false) {
                        self.top = (self.top + 7) & 7;
                        self.set(0, F80::INDEFINITE);
                    }
                } else {
                    self.clear_c1();
                    self.push(self.get(i));
                }
            }
            // FXCH
            (0xD9 | 0xDD | 0xDF, 1) => {
                self.clear_c1();
                if self.empty(0) || self.empty(i) {
                    if !self.stack_fault(false) {
                        return Outcome::Done;
                    }
                    for n in [0, i] {
                        if self.empty(n) {
                            self.set(n, F80::INDEFINITE);
                        }
                    }
                }
                self.exchange(i);
            }
            // FNOP
            (0xD9, 2) if i == 0 => {}
            // FST and FSTP, with their aliases
            (0xDD, 2 | 3) | (0xD9, 3) | (0xDF, 2 | 3) => {
                self.clear_c1();
                let v = if self.empty(0) {
                    if !self.stack_fault(false) {
                        return Outcome::Done;
                    }
                    F80::INDEFINITE
                } else {
                    self.get(0)
                };
                self.set(i, v);
                if opcode != 0xDD || reg == 3 {
                    self.pop();
                }
            }
            (0xD9, 4..=7) => return self.execute_function(modrm),
            // FUCOMPP
            (0xDA, 5) if i == 1 => self.compare_register(1, 2, true),
            // FNENI, FNDISI, FNCLEX, FNINIT, FNSETPM
            (0xDB, 4) => match i {
                0 | 1 | 4 => {}
                2 => self.status &= C0 | C1 | C2 | C3,
                3 => self.init(),
                _ => return Outcome::Invalid,
            },
            // FFREE and FFREEP
            (0xDD | 0xDF, 0) => {
                self.clear_c1();
                self.used &= !(1 << self.physical(i));
                if opcode == 0xDF {
                    self.pop();
                }
            }
            // FUCOM and FUCOMP
            (0xDD, 4 | 5) => self.compare_register(i, reg - 4, true),
            (0xDF, 4) if i == 0 => return Outcome::StatusToAx(self.status_word()),
            _ => return Outcome::Invalid,
        }
        Outcome::Done
    }

    fn compare_register(&mut self, i: u8, pops: u8, quiet: bool) {
        let go_on = if self.empty(0) || self.empty(i) {
            self.compare_underflow()
        } else {
            self.compare_with(self.get(i), self.ctx(), quiet)
        };
        if go_on {
            for _ in 0..pops {
                self.pop();
            }
        }
    }

    /// The instructions D9 E0 to D9 FF
    fn execute_function(&mut self, modrm: u8) -> Outcome {
        match modrm {
            // FCHS and FABS
            0xE0 | 0xE1 => {
                self.clear_c1();
                if self.empty(0) {
                    if self.stack_fault(false) {
                        self.set(0, F80::INDEFINITE);
                    }
                } else {
                    let v = self.get(0);
                    self.set(0, if modrm == 0xE0 { v.negate() } else { v.abs() });
                }
            }
            // FTST
            0xE4 => {
                if self.empty(0) {
                    self.compare_underflow();
                } else {
                    self.compare_with(F80::ZERO, self.ctx(), false);
                }
            }
            // FXAM
            0xE5 => {
                let v = self.get(0);
                self.clear_c1();
                self.status &= !(C0 | C2 | C3);
                self.status |= if v.sign() { C1 } else { 0 };
                self.status |= if self.empty(0) {
                    C3 | C0
                } else {
                    match v.class() {
                        Class::Unsupported => 0,
                        Class::QuietNan | Class::SignalingNan => C0,
                        Class::Normal => C2,
                        Class::Infinity => C2 | C0,
                        Class::Zero => C3,
                        Class::Denormal => C3 | C2,
                    }
                };
            }
            // FLD1, FLDL2T, FLDL2E, FLDPI, FLDLG2, FLDLN2, FLDZ
            0xE8..=0xEE => {
                self.clear_c1();
                self.push(wide::constant(self.rounding(), modrm - 0xE8));
            }
            // F2XM1
            0xF0 => self.unary(wide::exp2_m1),
            // FYL2X, FPATAN and FYL2XP1
            0xF1 | 0xF3 | 0xF9 => {
                if self.empty(0) || self.empty(1) {
                    if self.stack_fault(false) {
                        self.set(1, F80::INDEFINITE);
                        self.pop();
                    }
                    return Outcome::Done;
                }
                let mut ctx = self.ctx();
                let (x, y) = (self.get(0), self.get(1));
                let r = match modrm {
                    0xF1 => wide::y_log2_x(&mut ctx, y, x),
                    0xF3 => wide::atan2(&mut ctx, y, x),
                    _ => wide::y_log2_x_plus_1(&mut ctx, y, x),
                };
                if self.finish(&ctx) {
                    self.set(1, r);
                    self.pop();
                }
            }
            // FPTAN, FSINCOS: a result and a second one that is pushed
            0xF2 | 0xFB => {
                self.status &= !C2;
                if self.empty(0) || !self.empty(7) {
                    if self.stack_fault(!self.empty(0)) {
                        self.set(0, F80::INDEFINITE);
                        self.top = (self.top + 7) & 7;
                        self.set(0, F80::INDEFINITE);
                    }
                    return Outcome::Done;
                }
                let mut ctx = self.ctx();
                let v = self.get(0);
                let r = if modrm == 0xF2 {
                    wide::tan(&mut ctx, v).map(|t| (t, if t.is_nan() { t } else { F80::ONE }))
                } else {
                    wide::sin_cos(&mut ctx, v)
                };
                let Some((first, second)) = r else {
                    self.clear_c1();
                    self.status |= C2;
                    return Outcome::Done;
                };
                if self.finish(&ctx) {
                    self.set(0, first);
                    self.top = (self.top + 7) & 7;
                    self.set(0, second);
                }
            }
            // FXTRACT
            0xF4 => {
                if self.empty(0) || !self.empty(7) {
                    if self.stack_fault(!self.empty(0)) {
                        self.set(0, F80::INDEFINITE);
                        self.top = (self.top + 7) & 7;
                        self.set(0, F80::INDEFINITE);
                    }
                    return Outcome::Done;
                }
                let mut ctx = self.ctx();
                let (exponent, significand) = extract(&mut ctx, self.get(0));
                if self.finish(&ctx) {
                    self.set(0, exponent);
                    self.top = (self.top + 7) & 7;
                    self.set(0, significand);
                }
            }
            // FPREM1 and FPREM
            0xF5 | 0xF8 => {
                self.status &= !C2;
                if self.empty(0) || self.empty(1) {
                    if self.stack_fault(false) {
                        self.set(0, F80::INDEFINITE);
                    }
                    return Outcome::Done;
                }
                let mut ctx = self.ctx();
                let (r, quotient) = remainder(&mut ctx, self.get(0), self.get(1), modrm == 0xF5);
                if self.finish(&ctx) {
                    self.set(0, r);
                    if quotient != Quotient::Undefined {
                        self.status &= !(C0 | C1 | C3);
                    }
                    self.status |= match quotient {
                        Quotient::Undefined => 0,
                        Quotient::Partial => C2,
                        Quotient::Bits(q) => {
                            (if q & 1 != 0 { C1 } else { 0 })
                                | (if q & 2 != 0 { C3 } else { 0 })
                                | (if q & 4 != 0 { C0 } else { 0 })
                        }
                    };
                }
            }
            // FDECSTP and FINCSTP
            0xF6 | 0xF7 => {
                self.clear_c1();
                self.top = (self.top + if modrm == 0xF6 { 7 } else { 1 }) & 7;
            }
            // FSQRT
            0xFA => self.unary(sqrt),
            // FRNDINT
            0xFC => self.unary(round_to_integral),
            // FSCALE
            0xFD => {
                if self.empty(1) && !self.empty(0) {
                    if self.stack_fault(false) {
                        self.set(0, F80::INDEFINITE);
                    }
                } else {
                    let b = self.get(1);
                    self.unary(|ctx, a| scale(ctx, a, b));
                }
            }
            // FSIN and FCOS
            0xFE | 0xFF => {
                self.status &= !C2;
                if self.empty(0) {
                    if self.stack_fault(false) {
                        self.set(0, F80::INDEFINITE);
                    }
                    return Outcome::Done;
                }
                let mut ctx = self.ctx();
                let v = self.get(0);
                let r = if modrm == 0xFE {
                    wide::sin(&mut ctx, v)
                } else {
                    wide::cos(&mut ctx, v)
                };
                match r {
                    Some(r) => {
                        if self.finish(&ctx) {
                            self.set(0, r);
                        }
                    }
                    None => {
                        self.clear_c1();
                        self.status |= C2;
                    }
                }
            }
            _ => return Outcome::Invalid,
        }
        Outcome::Done
    }
}

#[cfg(test)]
mod tests;
