//! What the AMD K6-2 has beside the instructions of the Pentium MMX: 3DNow!, with
//! two numbers of single precision in each MMX register, and SYSCALL and SYSRET.
//!
//! 3DNow! has no infinities, no numbers that are not numbers and no exceptions: a
//! result that is too large becomes the largest number, and one that is too small
//! becomes zero. Its results are rounded to the nearest number, except for the
//! conversions from and to integers. AMD calls what comes out for numbers with the
//! highest exponent undefined; here they are what the bits say, up to 2^129.
//!
//! PFRCP and PFRSQRT read a table in the processor, which AMD did not publish. Here
//! they have the exact result with 16 and 17 bits, where AMD promises 14 and 15, so
//! the last bits can differ from those of a real K6-2. So can the last bit after the
//! steps that refine them, for which the chip seems to keep more than 24 bits.
//!
//! References: AMD 3DNow! Technology Manual (21928G); AMD SYSCALL and SYSRET
//! Instruction Specification (21086C); AMD Processor Recognition (20734P).

use super::*;

/// Extended Feature Enable Register, and its bit for SYSCALL and SYSRET
const MSR_EFER: u32 = 0xC000_0080;
const EFER_SCE: u64 = 1;
/// The address and the segments of SYSCALL and SYSRET
const MSR_STAR: u32 = 0xC000_0081;

/// CPUID function 1: family 5, model 8, stepping 12
const SIGNATURE: u32 = 0x058C;
/// CPUID function 1, EDX: FPU, PSE, TSC, MSR, machine check exception, CMPXCHG8B,
/// PGE and MMX. The chip has VME and DE too.
const FEATURES: u32 = 0x0080_21B9;
/// CPUID function 80000001h, EDX, has SYSCALL and 3DNow! too
const EXTENDED_FEATURES: u32 = FEATURES | 1 << 11 | 1 << 31;

/// The number in half a register. Numbers without the leading 1 count as zero.
#[inline(always)]
fn number(bits: u32) -> f64 {
    match bits >> 23 & 0xFF {
        0 => f64::from(f32::from_bits(bits & 1 << 31)),
        // One exponent more than single precision has otherwise
        0xFF => f64::from(f32::from_bits(bits - (1 << 23))) * 2.0,
        _ => f64::from(f32::from_bits(bits)),
    }
}

/// The nearest number with 24 bits, within the limits. The exact sum or product of
/// two numbers, rounded to an `f64` first, gives the same.
#[inline(always)]
fn rounded(v: f64) -> u32 {
    let v = v as f32;
    let nearest = if v.abs() < f32::MIN_POSITIVE {
        0f32.copysign(v)
    } else {
        v.clamp(f32::MIN, f32::MAX)
    };
    nearest.to_bits()
}

/// If nothing is left, the zero has the sign of `a`.
#[inline(always)]
fn sum(a: f64, b: f64) -> u32 {
    let v = a + b;
    rounded(if v == 0.0 && a != 0.0 {
        v.copysign(a)
    } else {
        v
    })
}

/// A number cut down to 24 bits
#[inline(always)]
fn from_integer(v: u32) -> u32 {
    let v = v as i32;
    let size = v.unsigned_abs();
    let extra = 8u32.saturating_sub(size.leading_zeros());
    let cut = (size >> extra << extra) as f32;
    if v < 0 { -cut } else { cut }.to_bits()
}

/// `v` with `bits` bits
#[inline(always)]
fn estimate(v: f64, bits: u32) -> u32 {
    let extra = 24 - bits;
    let rounded = rounded(v);
    // The carry can go into the exponent, but the largest number stays
    match rounded.wrapping_add(1 << (extra - 1)) >> extra << extra {
        v if v & 0x7F80_0000 == 0x7F80_0000 => rounded,
        v => v,
    }
}

/// Do the same with both halves of two registers
#[inline(always)]
fn halves(a: u64, b: u64, f: impl Fn(u32, u32) -> u32) -> u64 {
    let high = f((a >> 32) as u32, (b >> 32) as u32);
    f(a as u32, b as u32) as u64 | (high as u64) << 32
}

/// The same with the numbers in them
#[inline(always)]
fn numbers(a: u64, b: u64, f: impl Fn(f64, f64) -> u32) -> u64 {
    halves(a, b, |a, b| f(number(a), number(b)))
}

/// Whether the K6-2 has a 3DNow! instruction. The Athlon added five.
pub(super) fn is_operation(op: u8) -> bool {
    matches!(
        op,
        0x0D | 0x1D
            | 0x90
            | 0x94
            | 0x96
            | 0x97
            | 0x9A
            | 0x9E
            | 0xA0
            | 0xA4
            | 0xA6
            | 0xA7
            | 0xAA
            | 0xAE
            | 0xB0
            | 0xB4
            | 0xB6
            | 0xB7
            | 0xBF
    )
}

/// The result of a 3DNow! instruction with destination `a` and source `b`. `op` is
/// the last byte of the instruction.
#[inline(always)]
pub(super) fn operate(op: u8, a: u64, b: u64) -> u64 {
    let mask = |set: bool| if set { u32::MAX } else { 0 };
    // A zero is positive
    let chosen = |v: f64| rounded(if v == 0.0 { 0.0 } else { v });
    let both = |v: u32| v as u64 | (v as u64) << 32;
    let source = number(b as u32);
    match op {
        // PI2FD, PF2ID
        0x0D => halves(a, b, |_, b| from_integer(b)),
        0x1D => numbers(a, b, |_, b| b as i32 as u32),
        // PFCMPGE, PFCMPGT, PFCMPEQ
        0x90 => numbers(a, b, |a, b| mask(a >= b)),
        0xA0 => numbers(a, b, |a, b| mask(a > b)),
        0xB0 => numbers(a, b, |a, b| mask(a == b)),
        // PFMIN, PFMAX
        0x94 => numbers(a, b, |a, b| chosen(if a < b { a } else { b })),
        0xA4 => numbers(a, b, |a, b| chosen(if a > b { a } else { b })),
        // PFRCP, PFRSQRT: of the low number, for both halves
        0x96 if source == 0.0 => both(rounded(f64::MAX.copysign(source))),
        0x96 => both(estimate(1.0 / source, 16)),
        0x97 if source == 0.0 => both(rounded(f64::MAX.copysign(source))),
        0x97 => both(estimate((1.0 / source.abs().sqrt()).copysign(source), 17)),
        // PFADD, PFSUB, PFSUBR, PFMUL
        0x9E => numbers(a, b, sum),
        0x9A => numbers(a, b, |a, b| sum(a, -b)),
        0xAA => numbers(a, b, |a, b| sum(b, -a)),
        0xB4 => numbers(a, b, |a, b| rounded(a * b)),
        // PFACC
        0xAE => {
            let of = |v: u64| sum(number(v as u32), number((v >> 32) as u32));
            of(a) as u64 | (of(b) as u64) << 32
        }
        // PFRCPIT1, PFRSQIT1, PFRCPIT2: the steps that make an estimate exact
        0xA6 | 0xA7 => numbers(a, b, |a, b| {
            let product = a * b;
            rounded(match op {
                _ if product == 0.0 => product,
                0xA6 => 2.0 - product,
                _ => (3.0 - product) / 2.0,
            })
        }),
        0xB6 => numbers(a, b, |a, b| rounded(a * b)),
        // PMULHRW
        0xB7 => (0..4).fold(0, |result, i| {
            let word = |v: u64| (v >> (16 * i)) as i16 as i32;
            let high = (word(a) * word(b) + 0x8000) >> 16;
            result | (high as u16 as u64) << (16 * i)
        }),
        // PAVGUSB
        _ => (0..8).fold(0, |result, i| {
            let byte = |v: u64| v >> (8 * i) & 0xFF;
            result | (byte(a) + byte(b)).div_ceil(2) << (8 * i)
        }),
    }
}

impl<M: Memory8086> Cpu8086<M> {
    /// Two-byte instructions of the K6-2. None if it is another one.
    pub(super) fn exec_k6_0f(&mut self) -> Option<u32> {
        if !self.model.supports_3dnow_instructions() {
            return None;
        }
        let op2 = self.read(SEG_CS, self.ip);
        if !matches!(op2, 0x05 | 0x07 | 0x0D..=0x0F) {
            return None;
        }
        self.fetch_u8();
        let cycles = match op2 {
            0x05 => self.syscall(),
            0x07 => self.sysret(),
            // PREFETCH and PREFETCHW, which do nothing without a cache
            0x0D => {
                let (modbits, _, rm) = Self::decode_modrm(self.fetch_u8());
                if modbits == 0b11 {
                    self.raise_ud();
                } else {
                    self.operand_address(modbits, rm);
                }
                1
            }
            // FEMMS. AMD leaves open what is in the registers after it.
            0x0E => self.exec_mmx(0x77),
            _ => self.exec_3dnow(),
        };
        self.cycles += cycles as u64;
        Some(cycles)
    }

    /// 0Fh 0Fh, ModR/M and its bytes, and then the byte that says what to do
    fn exec_3dnow(&mut self) -> u32 {
        let (modbits, reg, rm) = Self::decode_modrm(self.fetch_u8());
        let address = (modbits != 0b11).then(|| self.operand_address(modbits, rm));
        let op = self.fetch_u8();
        if !is_operation(op) {
            self.raise_ud();
            return 1;
        }
        if !self.mmx_ready() {
            return 1;
        }
        let b = if let Some((segment, offset)) = address {
            let mut bytes = [0; 8];
            self.read_block(segment, offset, &mut bytes);
            if self.pending_fault.is_some() {
                return 1;
            }
            u64::from_le_bytes(bytes)
        } else {
            self.fpu.mmx(rm)
        };
        self.fpu.set_mmx(reg, operate(op, self.fpu.mmx(reg), b));
        self.fpu.start_mmx();
        1
    }

    /// SYSCALL and SYSRET need an operating system that turns them on
    fn has_system_calls(&mut self) -> bool {
        let is_on = self.msr(MSR_EFER) & EFER_SCE != 0;
        if !is_on {
            self.raise_ud();
        }
        is_on
    }

    /// SYSCALL: to ring 0, at the address in STAR, with the way back in ECX
    fn syscall(&mut self) -> u32 {
        if !self.has_system_calls() {
            return 2;
        }
        let star = self.msr(MSR_STAR);
        let cs = (star >> 32) as u16 & !3;
        self.cx = self.ip;
        self.flags &= !(pmode::FLAG_VM | FLAG_IF);
        self.flat_code_and_stack(cs, cs.wrapping_add(8), 0);
        self.ip = star as u32;
        10
    }

    /// SYSRET: to ring 3, at ECX. The stack pointer is a matter of the programs.
    fn sysret(&mut self) -> u32 {
        if !self.has_system_calls() {
            return 2;
        }
        if self.cpl() != 0 {
            self.raise_gp(0);
            return 2;
        }
        let cs = (self.msr(MSR_STAR) >> 48) as u16 & !3;
        self.flags |= FLAG_IF;
        self.flat_code_and_stack(cs, cs.wrapping_add(8), 3);
        self.ip = self.cx;
        10
    }

    /// What CPUID gives in EAX, EBX, ECX and EDX
    pub(super) fn k6_cpuid(function: u32) -> [u32; 4] {
        let text = |t: &[u8; 16]| {
            std::array::from_fn(|i| u32::from_le_bytes(t[4 * i..4 * i + 4].try_into().unwrap()))
        };
        match function {
            0 => {
                let [b, d, c, _] = text(b"AuthenticAMD\0\0\0\0");
                [1, b, c, d]
            }
            1 => [SIGNATURE, 0, 0, FEATURES],
            0x8000_0000 => [0x8000_0005, 0, 0, 0],
            0x8000_0001 => [SIGNATURE + 0x100, 0, 0, EXTENDED_FEATURES],
            0x8000_0002 => text(b"AMD-K6(tm)-2 Pro"),
            0x8000_0003 => text(b"cessor\0\0\0\0\0\0\0\0\0\0"),
            // TLBs with 128 and 64 entries, and two caches of 32 KB
            0x8000_0005 => [0, 0x0280_0140, 0x2002_0220, 0x2002_0220],
            _ => [0; 4],
        }
    }
}
