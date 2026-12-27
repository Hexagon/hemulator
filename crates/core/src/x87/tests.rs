use super::*;

const PROTECTED: Layout = Layout {
    op32: true,
    protected: true,
};

fn f64_of(v: F80) -> f64 {
    f64::from_bits(to_f64(&mut Ctx::default(), v))
}

fn fpu_with(values: &[f64]) -> X87 {
    let mut fpu = X87::new();
    for v in values {
        fpu.load(0xDD, 0x00, &v.to_bits().to_le_bytes(), PROTECTED);
    }
    fpu
}

fn top(fpu: &X87) -> f64 {
    f64_of(fpu.st(0).expect("not empty"))
}

#[test]
fn arithmetic_directions() {
    // (opcode, modrm, ST(0) after) with ST(0) = 3 and ST(1) = 12
    for (opcode, modrm, expected) in [
        (0xD8, 0xC1, 15.0),
        (0xD8, 0xC9, 36.0),
        (0xD8, 0xE1, -9.0),
        (0xD8, 0xE9, 9.0),
        (0xD8, 0xF1, 0.25),
        (0xD8, 0xF9, 4.0),
        (0xDE, 0xC1, 15.0),
        (0xDE, 0xE1, -9.0),
        (0xDE, 0xE9, 9.0),
        (0xDE, 0xF1, 0.25),
        (0xDE, 0xF9, 4.0),
    ] {
        let mut fpu = fpu_with(&[12.0, 3.0]);
        assert_eq!(fpu.execute_register(opcode, modrm), Outcome::Done);
        assert_eq!(top(&fpu), expected, "{opcode:02X} {modrm:02X}");
        assert_eq!(fpu.st(1).is_none(), opcode == 0xDE);
    }
}

#[test]
fn stack_overflow_and_underflow() {
    let mut fpu = fpu_with(&[1.0; 8]);
    assert_eq!(fpu.status_word() & (EX_INVALID | SF), 0);
    fpu.execute_register(0xD9, 0xE8);
    assert_eq!(
        fpu.status_word() & (EX_INVALID | SF | C1),
        EX_INVALID | SF | C1
    );
    assert_eq!(fpu.st(0), Some(F80::INDEFINITE));

    let mut fpu = X87::new();
    fpu.execute_register(0xD9, 0xFA);
    assert_eq!(fpu.status_word() & (EX_INVALID | SF | C1), EX_INVALID | SF);
    assert_eq!(fpu.st(0), Some(F80::INDEFINITE));
}

#[test]
fn unmasked_exception_keeps_the_operands() {
    let mut fpu = fpu_with(&[0.0, 1.0]);
    fpu.load(0xD9, 0x28, &0x037Bu16.to_le_bytes(), PROTECTED);
    // 1 / 0
    fpu.execute_register(0xDE, 0xF1);
    assert!(fpu.exception_pending());
    assert_eq!(top(&fpu), 1.0);
    assert_eq!(fpu.st(1).map(f64_of), Some(0.0));
    fpu.execute_register(0xDB, 0xE2);
    assert!(!fpu.exception_pending());
}

#[test]
fn environment_round_trip() {
    for (op32, protected) in [(false, false), (false, true), (true, false), (true, true)] {
        let layout = Layout { op32, protected };
        let mut fpu = fpu_with(&[1.5, -2.0, f64::INFINITY]);
        fpu.note_instruction(0x5C1, (0x1234, 0x4321));
        fpu.note_operand((0x2345, 0x5432));
        let mut first = [0; MAX_OPERAND];
        assert!(fpu.store(0xDD, 0x30, &mut first, layout));
        assert_eq!(fpu.tag_word(), 0xFFFF, "FNSAVE initializes");
        fpu.load(0xDD, 0x20, &first, layout);
        assert_eq!(top(&fpu), f64::INFINITY);
        assert_eq!(fpu.st(3), None);
        let mut second = [0; MAX_OPERAND];
        fpu.store(0xDD, 0x30, &mut second, layout);
        assert_eq!(first, second);
    }
}

#[test]
fn bcd_round_trip() {
    let mut fpu = X87::new();
    let digits = [0x89, 0x67, 0x45, 0x23, 0x01, 0, 0, 0, 0x12, 0x80];
    fpu.load(0xDF, 0x20, &digits, PROTECTED);
    assert_eq!(top(&fpu), -120_000_000_123_456_789.0);
    let mut out = [0; MAX_OPERAND];
    assert!(fpu.store(0xDF, 0x30, &mut out, PROTECTED));
    assert_eq!(out[..10], digits);
}

#[test]
fn functions_agree_with_the_host() {
    let near = |a: f64, b: f64| (a - b).abs() <= b.abs() * 1e-15;
    for v in [0.1, 0.5, 0.7, 1.0, 2.0, -3.0, 100.0, 1e6] {
        for (modrm, f) in [(0xFE, f64::sin as fn(f64) -> f64), (0xFF, f64::cos)] {
            let mut fpu = fpu_with(&[v]);
            fpu.execute_register(0xD9, modrm);
            // The reduction with 66 bits of pi shows for large angles
            assert!((top(&fpu) - f(v)).abs() < 1e-12, "{modrm:02X} {v}");
        }
        let mut fpu = fpu_with(&[v, 3.0]);
        fpu.execute_register(0xD9, 0xF3);
        assert!(near(top(&fpu), v.atan2(3.0)));
        if v > 0.0 {
            let mut fpu = fpu_with(&[2.0, v]);
            fpu.execute_register(0xD9, 0xF1);
            assert!(near(top(&fpu), 2.0 * v.log2()) || v == 1.0 && top(&fpu) == 0.0);
        }
        if v.abs() <= 1.0 {
            let mut fpu = fpu_with(&[v]);
            fpu.execute_register(0xD9, 0xF0);
            assert!(near(top(&fpu), (v * std::f64::consts::LN_2).exp_m1()));
        }
    }
}

/// The FPU of the host runs the same instructions on random states, and the
/// complete state must be the same afterwards.
#[cfg(target_arch = "x86_64")]
mod host {
    use super::*;
    use std::arch::asm;

    macro_rules! instructions {
        ($(($a:literal, $b:literal)),* $(,)?) => {
            &[$((($a, $b), {
                // SAFETY: `state` is a 108-byte FNSAVE image, and FNINIT leaves
                // the FPU as Rust expects it. Exceptions that the state
                // unmasks are not delivered, because no waiting instruction
                // runs before FNINIT.
                unsafe fn run(state: *mut u8) {
                    asm!(
                        "frstor [{s}]",
                        concat!(".byte ", $a, ", ", $b),
                        "fnsave [{s}]",
                        s = in(reg) state,
                        out("st(0)") _, out("st(1)") _, out("st(2)") _, out("st(3)") _,
                        out("st(4)") _, out("st(5)") _, out("st(6)") _, out("st(7)") _,
                    );
                }
                run as unsafe fn(*mut u8)
            })),*]
        };
    }

    type Instruction = ((u8, u8), unsafe fn(*mut u8));

    /// Instructions whose results are exactly defined
    const EXACT: &[Instruction] = instructions![
        (0xD8, 0xC1),
        (0xD8, 0xC9),
        (0xD8, 0xD1),
        (0xD8, 0xD9),
        (0xD8, 0xE1),
        (0xD8, 0xE9),
        (0xD8, 0xF1),
        (0xD8, 0xF9),
        (0xDC, 0xC2),
        (0xDC, 0xCA),
        (0xDC, 0xE2),
        (0xDC, 0xEA),
        (0xDC, 0xF2),
        (0xDC, 0xFA),
        (0xDE, 0xC1),
        (0xDE, 0xC9),
        (0xDE, 0xD9),
        (0xDE, 0xE1),
        (0xDE, 0xE9),
        (0xDE, 0xF1),
        (0xDE, 0xF9),
        (0xD9, 0xC1),
        (0xD9, 0xC9),
        (0xD9, 0xE0),
        (0xD9, 0xE1),
        (0xD9, 0xE4),
        (0xD9, 0xE5),
        (0xD9, 0xE8),
        (0xD9, 0xE9),
        (0xD9, 0xEA),
        (0xD9, 0xEB),
        (0xD9, 0xEC),
        (0xD9, 0xED),
        (0xD9, 0xEE),
        (0xD9, 0xF4),
        (0xD9, 0xF6),
        (0xD9, 0xF7),
        (0xD9, 0xFA),
        (0xD9, 0xFC),
        (0xD9, 0xFD),
        (0xDA, 0xE9),
        (0xDD, 0xC1),
        (0xDD, 0xD1),
        (0xDD, 0xD9),
        (0xDD, 0xE1),
        (0xDD, 0xE9),
        (0xDB, 0xE2),
    ];

    /// The remainders: hosts reduce by different steps while C2 is set
    const REMAINDERS: &[Instruction] = instructions![(0xD9, 0xF5), (0xD9, 0xF8)];

    struct Random(u64);

    impl Random {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: u64) -> u64 {
            (self.next() >> 20) % n
        }

        fn number(&mut self, spread: u64) -> F80 {
            let sign = (self.next() & 0x8000) as u16;
            let m = match self.below(8) {
                0 => 0,
                1 => u64::MAX,
                2 => 1,
                3 => self.next() & 0xFFFF_FC00_0000_0000,
                4 => self.next() & 0xFFFF_FFFF_FFFF_F800,
                5 => 1 << self.below(63),
                _ => self.next(),
            } | 1 << 63;
            match self.below(24) {
                0 => F80::zero(sign != 0),
                1 => F80::infinity(sign != 0),
                2 => F80::from_bits(sign | 0x7FFF, m),
                3 => F80::from_bits(sign, m >> self.below(12)),
                4 => F80::from_bits(sign | self.below(0x7FFF) as u16, m),
                5 => F80::from_bits(sign | self.below(80) as u16, m),
                6 => F80::from_bits(sign | (0x7FFE - self.below(80)) as u16, m),
                7 => F80::from_bits(self.next() as u16, self.next()),
                _ => F80::from_bits(sign | (0x3FFF + self.below(2 * spread) - spread) as u16, m),
            }
        }
    }

    /// Processors of other makes differ in corner cases (the steps of FPREM,
    /// unmasked underflow, the last bits of functions)
    fn comparable() -> bool {
        let id = std::arch::x86_64::__cpuid(0);
        id.ebx == u32::from_le_bytes(*b"Genu")
    }

    fn check(list: &[Instruction], rounds: u32, spread: u64) {
        if !comparable() {
            return;
        }
        let mut random = Random(0x9E37_79B9_7F4A_7C15);
        for round in 0..rounds {
            for &((opcode, modrm), run) in list {
                let mut fpu = X87::new();
                fpu.control = 0x0040
                    | (random.below(4) as u16) << 10
                    | [0u16, 2, 3][random.below(3) as usize] << 8
                    | if random.below(4) == 0 {
                        random.next() as u16 & 0x3F
                    } else {
                        0x3F
                    };
                fpu.top = random.below(8) as u8;
                fpu.used = match random.below(8) {
                    0 => random.next() as u8,
                    _ => 0x0Fu8.rotate_left(fpu.top as u32),
                };
                fpu.status = random.next() as u16 & (C0 | C1 | C2 | C3);
                for r in &mut fpu.regs {
                    *r = random.number(spread);
                }
                let before = fpu.clone();
                let mut image = [0; MAX_OPERAND];
                fpu.clone().store(0xDD, 0x30, &mut image, PROTECTED);
                // SAFETY: see the macro
                unsafe { run(image.as_mut_ptr()) };
                let mut host = X87::new();
                host.load(0xDD, 0x20, &image, PROTECTED);
                fpu.execute_register(opcode, modrm);

                // Values of empty registers are leftovers
                let state = |f: &X87| {
                    let regs: Vec<_> = (0..8)
                        .map(|i| (f.used & 1 << i != 0).then(|| f.regs[i]))
                        .collect();
                    (f.control, format!("{:04X}", f.status), f.top, regs)
                };
                assert_eq!(
                    state(&fpu),
                    state(&host),
                    "{opcode:02X} {modrm:02X} round {round}\nfrom ST0 {:X?} ST1 {:X?} {:X?}",
                    before.get(0),
                    before.get(1),
                    before,
                );
            }
        }
    }

    #[test]
    fn arithmetic_matches() {
        check(EXACT, 4000, 70);
    }

    #[test]
    fn remainders_match() {
        check(REMAINDERS, 20000, 30);
    }

    #[test]
    fn loads_and_stores_match() {
        if !comparable() {
            return;
        }
        let mut random = Random(0x1234_5678_9ABC_DEF1);
        for _ in 0..100_000 {
            let mut fpu = X87::new();
            fpu.control = 0x037F & !0x0C00 | (random.below(4) as u16) << 10;
            let spread = [70, 200, 1100][random.below(3) as usize];
            fpu.push(random.number(spread));
            let mut image = [0; MAX_OPERAND];
            fpu.clone().store(0xDD, 0x30, &mut image, PROTECTED);
            macro_rules! store {
                ($opcode:literal, $modrm:literal, $n:literal, $text:literal) => {{
                    let mut state = image;
                    let mut host = [0u8; MAX_OPERAND];
                    // SAFETY: the buffers are large enough; FNSAVE leaves the
                    // FPU initialized
                    unsafe {
                        asm!(
                            "frstor [{s}]",
                            $text,
                            "fnsave [{s}]",
                            s = in(reg) state.as_mut_ptr(),
                            p = in(reg) host.as_mut_ptr(),
                            out("st(0)") _, out("st(1)") _, out("st(2)") _, out("st(3)") _,
                            out("st(4)") _, out("st(5)") _, out("st(6)") _, out("st(7)") _,
                        );
                    }
                    let mut mine = [0u8; MAX_OPERAND];
                    let mut f = fpu.clone();
                    assert!(f.store($opcode, $modrm, &mut mine, PROTECTED));
                    let status = u16::from_le_bytes([state[4], state[5]]);
                    assert_eq!(
                        (&mine[..$n], format!("{:04X}", f.status_word())),
                        (&host[..$n], format!("{status:04X}")),
                        "{} of {:X?} control {:04X}", $text, fpu.get(0), fpu.control
                    );
                }};
            }
            store!(0xD9, 0x18, 4, "fstp dword ptr [{p}]");
            store!(0xDD, 0x18, 8, "fstp qword ptr [{p}]");
            store!(0xDB, 0x38, 10, "fstp tbyte ptr [{p}]");
            store!(0xDF, 0x18, 2, "fistp word ptr [{p}]");
            store!(0xDB, 0x18, 4, "fistp dword ptr [{p}]");
            store!(0xDF, 0x38, 8, "fistp qword ptr [{p}]");
            store!(0xDF, 0x30, 10, "fbstp [{p}]");

            let bits = match random.below(4) {
                0 => random.next() & 0x800F_FFFF_FFFF_FFFF,
                1 => random.next() | 0x7FF0_0000_0000_0000,
                _ => random.next(),
            };
            macro_rules! load {
                ($opcode:literal, $modrm:literal, $value:expr, $text:literal) => {{
                    let value = $value.to_le_bytes();
                    let mut state = [0u8; MAX_OPERAND];
                    // SAFETY: as above
                    unsafe {
                        asm!(
                            "fninit",
                            $text,
                            "fnsave [{s}]",
                            s = in(reg) state.as_mut_ptr(),
                            p = in(reg) value.as_ptr(),
                            out("st(0)") _, out("st(1)") _, out("st(2)") _, out("st(3)") _,
                            out("st(4)") _, out("st(5)") _, out("st(6)") _, out("st(7)") _,
                        );
                    }
                    let mut host = X87::new();
                    host.load(0xDD, 0x20, &state, PROTECTED);
                    let mut f = X87::new();
                    f.load($opcode, $modrm, &value, PROTECTED);
                    assert_eq!(
                        (f.st(0), f.status_word()),
                        (host.st(0), host.status_word()),
                        "{} of {:X}", $text, bits
                    );
                }};
            }
            load!(0xD9, 0x00, (bits >> 32) as u32, "fld dword ptr [{p}]");
            load!(0xDD, 0x00, bits, "fld qword ptr [{p}]");
            load!(0xDF, 0x28, bits, "fild qword ptr [{p}]");
            load!(0xDB, 0x00, bits as u32, "fild dword ptr [{p}]");
            load!(0xDF, 0x00, bits as u16, "fild word ptr [{p}]");
        }
    }

    /// The functions are not rounded the same way on all processors
    #[test]
    fn functions_match_within_a_unit() {
        const FUNCTIONS: &[Instruction] = instructions![
            (0xD9, 0xF0),
            (0xD9, 0xF1),
            (0xD9, 0xF2),
            (0xD9, 0xF3),
            (0xD9, 0xF9),
            (0xD9, 0xFB),
            (0xD9, 0xFE),
            (0xD9, 0xFF),
        ];
        if !comparable() {
            return;
        }
        let mut random = Random(0xDEAD_BEEF_0BAD_CAFE);
        for round in 0..3000 {
            for &((opcode, modrm), run) in FUNCTIONS {
                let mut fpu = X87::new();
                fpu.push(random.number(20));
                let mut x = random.number(20);
                let small = matches!(modrm, 0xF0 | 0xF9);
                if small {
                    // Defined for small operands
                    let e = 0x3FFD - random.below(30) as u16;
                    x = F80::from_bits(x.se & 0x8000 | e, x.m | 1 << 63);
                }
                if modrm == 0xF1 {
                    x = x.abs();
                }
                fpu.push(x);
                let before = fpu.clone();
                let mut image = [0; MAX_OPERAND];
                fpu.clone().store(0xDD, 0x30, &mut image, PROTECTED);
                // SAFETY: see the macro
                unsafe { run(image.as_mut_ptr()) };
                let mut host = X87::new();
                host.load(0xDD, 0x20, &image, PROTECTED);
                fpu.execute_register(opcode, modrm);
                assert_eq!(fpu.top, host.top);
                let flags = EX_INVALID | EX_ZERO_DIVIDE | C2;
                assert_eq!(
                    fpu.status & flags,
                    host.status & flags,
                    "{modrm:02X} {round}: {before:X?}"
                );
                for i in 0..2 {
                    let (Some(a), Some(b)) = (fpu.st(i), host.st(i)) else {
                        continue;
                    };
                    let line =
                        |v: F80| ((v.se & 0x7FFF) as i128) << 63 | (v.m & !(1 << 63)) as i128;
                    assert!(
                        a.sign() == b.sign() && (line(a) - line(b)).abs() <= 2,
                        "{modrm:02X} {round} ST({i}): {a:X?} for {b:X?}\n{before:X?}"
                    );
                }
            }
        }
    }
}

/// The instructions in `host.rs` against the integer arithmetic
#[test]
fn host_arithmetic_is_the_same() {
    use super::host::*;

    struct Random(u64);
    impl Random {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            (self.next() >> 20) % n
        }
        /// Often related numbers, so that sums cancel and halves are common
        fn number(&mut self) -> f64 {
            let sign = self.next() & 1 << 63;
            let fraction = match self.below(8) {
                0 => 0,
                1 => u64::MAX,
                2 => 1,
                3 => self.next() & 0xFFFF_FF00_0000_0000,
                4 => 1 << self.below(52),
                5 => self.next(),
                _ => self.next() & 0xFFFF_FFFF_E000_0000,
            } & ((1 << 52) - 1);
            let exponent = match self.below(16) {
                0 => return f64::from_bits(sign),
                1 => self.below(0x800),
                2 => self.below(3),
                3 => 0x7FF - self.below(3),
                4 => 1023 - 128 + self.below(8),
                5 => 1023 + 124 + self.below(6),
                _ => 1023 - 4 + self.below(36),
            };
            f64::from_bits(sign | exponent << 52 | fraction)
        }
    }

    type Quick = fn(&mut X87, f64) -> bool;
    let registers: &[(u8, u8, Quick)] = &[
        (0xD8, 0xC1, |f, _| {
            f.arithmetic_registers::<ADD>(1, false, false)
        }),
        (0xD8, 0xC0, |f, _| {
            f.arithmetic_registers::<ADD>(0, false, false)
        }),
        (0xD8, 0xCA, |f, _| {
            f.arithmetic_registers::<MUL>(2, false, false)
        }),
        (0xD8, 0xE1, |f, _| {
            f.arithmetic_registers::<SUB>(1, false, false)
        }),
        (0xDC, 0xE1, |f, _| {
            f.arithmetic_registers::<SUB>(1, true, false)
        }),
        (0xDE, 0xE9, |f, _| {
            f.arithmetic_registers::<SUBR>(1, true, true)
        }),
        (0xDE, 0xC9, |f, _| {
            f.arithmetic_registers::<MUL>(1, true, true)
        }),
        (0xDE, 0xF1, |f, _| {
            f.arithmetic_registers::<DIV>(1, true, true)
        }),
        (0xD8, 0xF9, |f, _| {
            f.arithmetic_registers::<DIVR>(1, false, false)
        }),
        (0xD8, 0xD1, |f, _| f.compare_registers(1, 0)),
        (0xDE, 0xD9, |f, _| f.compare_registers(1, 2)),
        (0xD9, 0xE4, |f, _| f.compare_f64(0.0, 0)),
        (0xD9, 0xC1, |f, _| f.push_register(1)),
        (0xD9, 0xC9, |f, _| f.exchange_registers(1)),
        (0xD9, 0xC8, |f, _| f.exchange_registers(0)),
        (0xDD, 0xD2, |f, _| f.copy_top(2, false)),
        (0xDD, 0xD9, |f, _| f.copy_top(1, true)),
        (0xD9, 0xE0, |f, _| f.change_sign(false)),
        (0xD9, 0xE1, |f, _| f.change_sign(true)),
        (0xD9, 0xE8, |f, _| f.push_f64(1.0)),
        (0xD9, 0xEE, |f, _| f.push_f64(0.0)),
        (0xD9, 0xFA, |f, _| f.square_root()),
        (0xD9, 0xFC, |f, _| f.round_top()),
    ];
    let memory: &[(u8, u8, Quick)] = &[
        (0xDC, 0x00, |f, v| f.arithmetic_f64::<ADD>(v)),
        (0xDC, 0x08, |f, v| f.arithmetic_f64::<MUL>(v)),
        (0xDC, 0x28, |f, v| f.arithmetic_f64::<SUBR>(v)),
        (0xDC, 0x30, |f, v| f.arithmetic_f64::<DIV>(v)),
        (0xDC, 0x18, |f, v| f.compare_f64(v, 1)),
        (0xDD, 0x00, |f, v| f.push_f64(v)),
        (0xDF, 0x28, |f, v| f.push_integer(v.to_bits() as i64)),
    ];
    let state = |f: &X87| {
        let regs: Vec<_> = (0..8).map(|i| f.st(i)).collect();
        (f.control, f.status_word(), f.tag_word(), regs)
    };
    let mut random = Random(0x0123_4567_89AB_CDEF);
    let mut done = vec![0; registers.len() + memory.len() + 5];
    // Those that had a number in ST(0) that is no double
    let mut wide = vec![0u32; done.len()];
    for round in 0..200_000 {
        let mut fpu = X87::new();
        fpu.control = match random.below(8) {
            0 => random.next() as u16 & 0x0F3F | 0x40,
            n => [0x007F, 0x027F, 0x037F][n as usize % 3],
        };
        fpu.top = random.below(8) as u8;
        fpu.status = random.next() as u16 & 0x4720;
        for _ in 0..random.below(5) {
            let v = random.number();
            if random.below(16) == 0 || !fpu.push_f64(v) {
                fpu.load(0xDD, 0, &random.next().to_le_bytes(), PROTECTED);
            }
        }
        // Numbers with more bits than a double, in some of the registers
        if round % 3 != 0 {
            for _ in 0..random.below(4) {
                let by = random.number().to_bits().to_le_bytes();
                let (control, status) = (fpu.control, fpu.status);
                fpu.control |= 0x033F;
                fpu.load(
                    0xDC,
                    [0x30, 0x08, 0x00][random.below(3) as usize],
                    &by,
                    PROTECTED,
                );
                (fpu.control, fpu.status) = (control, status);
                let other = random.below(8) as u8;
                if !fpu.empty(0) && !fpu.empty(other) {
                    fpu.exchange(other);
                }
            }
        }
        fpu.update_summary();
        let mut software = fpu.clone();
        let n = round % done.len();
        let was_wide = fpu.st(0).is_some_and(|v| v.m & 0x7FF != 0);
        let (operand, mut data) = (random.number(), [0; MAX_OPERAND]);
        let same;
        if let Some(&(opcode, modrm, quick)) = registers.get(n) {
            same = quick(&mut fpu, operand);
            software.execute_register(opcode, modrm);
        } else if let Some(&(opcode, modrm, quick)) = memory.get(n - registers.len()) {
            same = quick(&mut fpu, operand);
            let bytes = operand.to_bits().to_le_bytes();
            software.load(opcode, modrm, &bytes, PROTECTED);
        } else {
            let pop = round & 64 != 0;
            let k = n - registers.len() - memory.len();
            let (opcode, modrm, size) = [
                (0xD9, 0x10, 4),
                (0xDD, 0x10, 8),
                (0xDF, 0x10, 2),
                (0xDB, 0x10, 4),
                (0xDF, 0x38, 8),
            ][k];
            let pop = pop || k == 4;
            let value = match k {
                0 => fpu.top_as_f32().map(|v| {
                    fpu.stored(v, pop);
                    v.value as u64
                }),
                1 => fpu.top_as_f64().map(|v| {
                    fpu.stored(v, pop);
                    v.value
                }),
                _ => fpu.top_as_integer(size * 8).map(|v| {
                    fpu.stored(v, pop);
                    v.value as u64
                }),
            };
            same = value.is_some();
            if let Some(v) = value {
                assert!(software.store(opcode, modrm | (pop as u8) << 3, &mut data, PROTECTED));
                let size = size as usize;
                assert_eq!(data[..size], v.to_le_bytes()[..size], "{n} round {round}");
            }
        }
        if same {
            done[n] += 1;
            wide[n] += was_wide as u32;
            assert_eq!(
                state(&fpu),
                state(&software),
                "{n} round {round} {operand:e}"
            );
        }
    }
    // Most of them can be done this way
    assert!(done.iter().all(|&n| n > 300), "{done:?}");
    // FRNDINT (22) has no such way
    let enough = |(i, &n): (usize, &u32)| n > 50 || i == 22;
    assert!(wide.iter().enumerate().all(enough), "{wide:?}");
}
