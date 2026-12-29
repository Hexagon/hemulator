//! What the Pentium III adds: SSE and more MMX. The results are compared with
//! those of the host's processor.

use super::tests_386_system::{flat32_with, Mem, HANDLER, IDT};
use crate::cpu_8086::{Cpu8086, CpuModel};

const DATA: u32 = 0x2_0000;
/// CR4: OSFXSR and OSXMMEXCPT
const SSE_ON: u32 = 0x600;
/// All exceptions masked
const MASKED: u32 = 0x1F80;

/// Run `code` in ring 0 on a Pentium III with CR4 and MXCSR set. #GP goes to the
/// same HLT as #UD, #NM and #PF, #XM to the one after it.
fn p3_with(cr4: u32, setup: impl FnOnce(&mut Cpu8086<Mem>), code: &[u8]) -> Cpu8086<Mem> {
    flat32_with(
        |cpu| {
            cpu.set_model(CpuModel::IntelPentiumIII);
            cpu.set_fpu_fitted(true);
            cpu.cr4 = cr4;
            let gate = cpu.memory.r32(IDT + 6 * 8);
            let high = cpu.memory.r32(IDT + 6 * 8 + 4);
            for (vector, more) in [(13, 0), (19, 0x100)] {
                cpu.memory.w32(IDT + vector * 8, gate + more);
                cpu.memory.w32(IDT + vector * 8 + 4, high);
            }
            cpu.memory.load(HANDLER + 0x100, &[0xF4]);
            setup(cpu);
        },
        code,
    )
}

fn p3(xmm: [[u32; 4]; 2], mxcsr: u32, code: &[u8]) -> Cpu8086<Mem> {
    let setup = |cpu: &mut Cpu8086<Mem>| {
        cpu.xmm[..2].copy_from_slice(&xmm);
        cpu.mxcsr = mxcsr;
    };
    p3_with(SSE_ON, setup, code)
}

fn faulted(cpu: &Cpu8086<Mem>) -> bool {
    cpu.ip == HANDLER + 1
}

fn simd_exception(cpu: &Cpu8086<Mem>) -> bool {
    cpu.ip == HANDLER + 0x101
}

const ONE: u32 = 0x3F80_0000;
const TWO: u32 = 0x4000_0000;
const HALF: u32 = 0x3F00_0000;

#[test]
fn cpuid_has_sse() {
    let cpu = p3([[0; 4]; 2], MASKED, &[0xB8, 1, 0, 0, 0, 0x0F, 0xA2]);
    assert_eq!((cpu.ax, cpu.dx), (0x0673, 0x0383_F9F9));
}

#[test]
fn older_processors_do_not_have_sse() {
    for code in [
        &[0x0Fu8, 0x58, 0xC1] as &[u8],  // addps xmm0,xmm1
        &[0x0F, 0x28, 0xC1],             // movaps xmm0,xmm1
        &[0xF3, 0x0F, 0x10, 0xC1],       // movss xmm0,xmm1
        &[0x0F, 0xAE, 0xF8],             // sfence
        &[0x0F, 0xAE, 0x1D, 0, 0, 2, 0], // stmxcsr [20000h]
        &[0x0F, 0x70, 0xC1, 0],          // pshufw mm0,mm1,0
        &[0x0F, 0xE0, 0xC1],             // pavgb mm0,mm1
    ] {
        let setup = |cpu: &mut Cpu8086<Mem>| cpu.set_model(CpuModel::IntelPentiumII);
        assert!(faulted(&p3_with(0x200, setup, code)), "{code:02X?}");
        assert!(!faulted(&p3([[0; 4]; 2], MASKED, code)), "{code:02X?}");
    }
    // The bit for its exceptions: mov eax,600h / mov cr4,eax
    let write = [0xB8, 0, 6, 0, 0, 0x0F, 0x22, 0xE0];
    let setup = |cpu: &mut Cpu8086<Mem>| cpu.set_model(CpuModel::IntelPentiumII);
    assert!(faulted(&p3_with(0, setup, &write)));
    assert_eq!(p3_with(0, |_| {}, &write).cr4, 0x600);
}

#[test]
fn the_operating_system_turns_it_on() {
    let addps = [0x0F, 0x58, 0xC1];
    assert!(faulted(&p3_with(0, |_| {}, &addps)));
    // CR0.TS: #NM, also for PINSRW: mov eax,cr0 / or al,8 / mov cr0,eax
    for code in [&addps as &[u8], &[0x0F, 0xC4, 0xC1, 0]] {
        let mut program = vec![0x0F, 0x20, 0xC0, 0x0C, 8, 0x0F, 0x22, 0xC0];
        program.extend(code);
        assert!(faulted(&p3([[0; 4]; 2], MASKED, &program)));
    }
    // The new MMX instructions, PREFETCH and SFENCE work without
    let code = [
        0x0F, 0xE0, 0xC1, 0x0F, 0x18, 0x05, 0, 0, 0, 0xF0, 0x0F, 0xAE, 0xF8,
    ];
    assert!(!faulted(&p3_with(0, |_| {}, &code)));
}

#[test]
fn operands_of_sixteen_bytes_are_aligned() {
    for (code, needs) in [
        (&[0x0Fu8, 0x28] as &[u8], true), // movaps
        (&[0x0F, 0x29], true),
        (&[0x0F, 0x2B], true),  // movntps
        (&[0x0F, 0x58], true),  // addps
        (&[0x0F, 0x10], false), // movups
        (&[0x0F, 0x11], false),
        (&[0x0F, 0x16], false),       // movhps
        (&[0xF3, 0x0F, 0x58], false), // addss
    ] {
        let mut program = code.to_vec();
        program.push(0x05);
        program.extend((DATA + 8).to_le_bytes());
        let cpu = p3([[ONE; 4]; 2], MASKED, &program);
        assert_eq!(faulted(&cpu), needs, "{code:02X?}");
    }
}

#[test]
fn loads_and_stores_take_the_right_numbers() {
    let numbers = [0x11, 0x22, 0x33, 0x44];
    let run = |code: &[u8]| {
        let mut program = code.to_vec();
        program.push(0x05);
        program.extend(DATA.to_le_bytes());
        let setup = |cpu: &mut Cpu8086<Mem>| {
            cpu.xmm[0] = [1, 2, 3, 4];
            for (i, v) in (0..).zip(numbers) {
                cpu.memory.w32(DATA + 4 * i, v);
            }
        };
        let cpu = p3_with(SSE_ON, setup, &program);
        assert!(!faulted(&cpu), "{code:02X?}");
        (cpu.xmm[0], [0, 4, 8, 12].map(|i| cpu.memory.r32(DATA + i)))
    };
    let unchanged = [1, 2, 3, 4];
    for (code, register, memory) in [
        (&[0x0Fu8, 0x10] as &[u8], numbers, numbers),
        (&[0x0F, 0x28], numbers, numbers),
        (&[0xF3, 0x0F, 0x10], [0x11, 0, 0, 0], numbers),
        (&[0x0F, 0x12], [0x11, 0x22, 3, 4], numbers),
        (&[0x0F, 0x16], [1, 2, 0x11, 0x22], numbers),
        (&[0x0F, 0x11], unchanged, unchanged),
        (&[0x0F, 0x29], unchanged, unchanged),
        (&[0x0F, 0x2B], unchanged, unchanged),
        (&[0xF3, 0x0F, 0x11], unchanged, [1, 0x22, 0x33, 0x44]),
        (&[0x0F, 0x13], unchanged, [1, 2, 0x33, 0x44]),
        (&[0x0F, 0x17], unchanged, [3, 4, 0x33, 0x44]),
    ] {
        assert_eq!(run(code), (register, memory), "{code:02X?}");
    }
}

#[test]
fn maskmovq_writes_chosen_bytes() {
    let setup = |cpu: &mut Cpu8086<Mem>| {
        cpu.fpu.set_mmx(0, 0x8877_6655_4433_2211);
        cpu.fpu.set_mmx(1, 0x80FF_0000_7F00_8080);
        cpu.memory.w32(DATA, 0xEEEE_EEEE);
        cpu.memory.w32(DATA + 4, 0xEEEE_EEEE);
    };
    // mov edi,20000h / maskmovq mm0,mm1
    let cpu = p3_with(0, setup, &[0xBF, 0, 0, 2, 0, 0x0F, 0xF7, 0xC1]);
    let memory = [cpu.memory.r32(DATA), cpu.memory.r32(DATA + 4)];
    assert_eq!(memory, [0xEEEE_2211, 0x8877_EEEE]);
}

#[test]
fn exceptions_that_are_not_masked() {
    let divide = [0x0F, 0x5E, 0xC1]; // divps xmm0,xmm1
    let a = [ONE, 0x3F80_0001, 0, ONE];
    // 1 / 0 in the last number, and an inexact result in the second
    let b = [ONE, 0x40A0_0000, ONE, 0];
    let cpu = p3([a, b], MASKED, &divide);
    assert_eq!(cpu.mxcsr(), MASKED | 0x24);
    assert_eq!(cpu.xmm(0)[3], 0x7F80_0000);
    // Zero divide not masked: found before the calculation
    let cpu = p3([a, b], MASKED & !0x200, &divide);
    assert!(simd_exception(&cpu));
    assert_eq!((cpu.mxcsr(), cpu.xmm(0)), (MASKED & !0x200 | 4, a));
    // Precision not masked: after it
    let cpu = p3([a, b], MASKED & !0x1000, &divide);
    assert!(simd_exception(&cpu));
    assert_eq!((cpu.mxcsr(), cpu.xmm(0)), (MASKED & !0x1000 | 0x24, a));
    // Without CR4.OSXMMEXCPT it is #UD
    let setup = |cpu: &mut Cpu8086<Mem>| (cpu.xmm[0], cpu.mxcsr) = (a, 0);
    assert!(faulted(&p3_with(0x200, setup, &divide)));
    // A small result without rounding is only reported when it is not masked
    let small = [[0x0080_0000; 4], [HALF; 4]];
    let multiply = [0x0F, 0x59, 0xC1];
    let cpu = p3(small, MASKED, &multiply);
    assert_eq!((cpu.mxcsr(), cpu.xmm(0)[0]), (MASKED, 0x0040_0000));
    assert!(simd_exception(&p3(small, MASKED & !0x800, &multiply)));
}

#[test]
fn mxcsr_and_the_registers_are_saved() {
    let numbers = [[ONE, TWO, HALF, 7], [5, 6, 7, 8]];
    // fxsave [20000h] / xorps xmm0,xmm0 / ldmxcsr [20200h] / stmxcsr [20204h] /
    // fxrstor [20000h] / stmxcsr [20208h]
    let code = [
        0x0F, 0xAE, 0x05, 0, 0, 2, 0, 0x0F, 0x57, 0xC0, 0x0F, 0xAE, 0x15, 0, 2, 2, 0, 0x0F, 0xAE,
        0x1D, 4, 2, 2, 0, 0x0F, 0xAE, 0x0D, 0, 0, 2, 0, 0x0F, 0xAE, 0x1D, 8, 2, 2, 0,
    ];
    let run = |loaded: u32, cr4: u32| {
        let setup = |cpu: &mut Cpu8086<Mem>| {
            cpu.xmm[..2].copy_from_slice(&numbers);
            cpu.mxcsr = MASKED | 0x20;
            cpu.memory.w32(DATA + 0x200, loaded);
        };
        p3_with(cr4, setup, &code)
    };
    let cpu = run(0x9F80, SSE_ON);
    assert!(!faulted(&cpu));
    let read = |at: u32| cpu.memory.r32(DATA + at);
    assert_eq!((read(24), read(28)), (MASKED | 0x20, 0));
    assert_eq!([160, 164, 168, 172, 176].map(read), [ONE, TWO, HALF, 7, 5]);
    assert_eq!((read(0x204), read(0x208)), (0x9F80, MASKED | 0x20));
    assert_eq!(cpu.xmm(0), numbers[0]);
    // Bits that it does not have
    assert!(faulted(&run(0x1FC0, SSE_ON)));
    assert!(faulted(&run(0x1_1F80, SSE_ON)));
    // An operating system that does not know SSE: fxsave
    let setup = |cpu: &mut Cpu8086<Mem>| cpu.xmm[0] = numbers[0];
    let cpu = p3_with(0, setup, &code[..7]);
    assert!(!faulted(&cpu));
    assert_eq!(cpu.memory.r32(DATA + 160), 0);
}

/// The host's processor runs the same instructions on the same registers
#[cfg(target_arch = "x86_64")]
mod host {
    use super::*;
    use crate::cpu_8086::tests::tests_386_system::CODE;
    use std::arch::asm;

    /// XMM0, XMM1, MM0, MM1, EAX, ECX, the flags and MXCSR
    #[repr(C, align(16))]
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct State {
        xmm: [[u32; 4]; 2],
        mmx: [u64; 2],
        eax: u32,
        ecx: u32,
        mxcsr: u32,
        flags: u32,
    }

    macro_rules! instructions {
        ($([$($byte:literal)+])*) => {
            &[$((&[$($byte),+], {
                // SAFETY: `state` has the layout of `State`, which is aligned. All
                // exceptions are masked in its MXCSR. The registers used are
                // named, EMMS leaves the FPU as Rust expects it, and MXCSR gets
                // the value back that Rust expects.
                unsafe fn run(state: *mut State) {
                    let mut usual = 0u32;
                    asm!(
                        "stmxcsr [{usual}]",
                        "ldmxcsr [{s} + 56]",
                        "movaps xmm0, [{s}]",
                        "movaps xmm1, [{s} + 16]",
                        "movq mm0, [{s} + 32]",
                        "movq mm1, [{s} + 40]",
                        "mov eax, [{s} + 48]",
                        "mov ecx, [{s} + 52]",
                        concat!(".byte 0x90" $(, ", ", $byte)+),
                        "stmxcsr [{s} + 56]",
                        "ldmxcsr [{usual}]",
                        "movaps [{s}], xmm0",
                        "movaps [{s} + 16], xmm1",
                        "movq [{s} + 32], mm0",
                        "movq [{s} + 40], mm1",
                        "mov [{s} + 48], eax",
                        "mov [{s} + 52], ecx",
                        "pushfq",
                        "pop rax",
                        "mov [{s} + 60], eax",
                        "emms",
                        s = in(reg) state,
                        usual = in(reg) &mut usual,
                        out("eax") _, out("ecx") _,
                        out("xmm0") _, out("xmm1") _,
                        out("mm0") _, out("mm1") _, out("mm2") _, out("mm3") _,
                        out("mm4") _, out("mm5") _, out("mm6") _, out("mm7") _,
                        out("st(0)") _, out("st(1)") _, out("st(2)") _, out("st(3)") _,
                        out("st(4)") _, out("st(5)") _, out("st(6)") _, out("st(7)") _,
                    );
                }
                run as unsafe fn(*mut State)
            })),*]
        };
    }

    type Instruction = (&'static [u8], unsafe fn(*mut State));

    /// On register 0 and register 1
    const INSTRUCTIONS: &[Instruction] = instructions![
        [0x0F 0x10 0xC1] [0x0F 0x11 0xC1] [0xF3 0x0F 0x10 0xC1] [0xF3 0x0F 0x11 0xC1]
        [0x0F 0x12 0xC1] [0x0F 0x14 0xC1] [0x0F 0x15 0xC1] [0x0F 0x16 0xC1]
        [0x0F 0x28 0xC1] [0x0F 0x29 0xC1]
        [0x0F 0x2A 0xC1] [0xF3 0x0F 0x2A 0xC1] [0x0F 0x2C 0xC1] [0xF3 0x0F 0x2C 0xC1]
        [0x0F 0x2D 0xC1] [0xF3 0x0F 0x2D 0xC1] [0x0F 0x2E 0xC1] [0x0F 0x2F 0xC1]
        [0x0F 0x50 0xC1] [0x0F 0x51 0xC1] [0xF3 0x0F 0x51 0xC1]
        [0x0F 0x52 0xC1] [0xF3 0x0F 0x52 0xC1] [0x0F 0x53 0xC1] [0xF3 0x0F 0x53 0xC1]
        [0x0F 0x54 0xC1] [0x0F 0x55 0xC1] [0x0F 0x56 0xC1] [0x0F 0x57 0xC1]
        [0x0F 0x58 0xC1] [0xF3 0x0F 0x58 0xC1] [0x0F 0x59 0xC1] [0xF3 0x0F 0x59 0xC1]
        [0x0F 0x5C 0xC1] [0xF3 0x0F 0x5C 0xC1] [0x0F 0x5D 0xC1] [0xF3 0x0F 0x5D 0xC1]
        [0x0F 0x5E 0xC1] [0xF3 0x0F 0x5E 0xC1] [0x0F 0x5F 0xC1] [0xF3 0x0F 0x5F 0xC1]
        [0x0F 0xC2 0xC1 0] [0x0F 0xC2 0xC1 1] [0x0F 0xC2 0xC1 2] [0x0F 0xC2 0xC1 3]
        [0x0F 0xC2 0xC1 4] [0x0F 0xC2 0xC1 5] [0x0F 0xC2 0xC1 6] [0x0F 0xC2 0xC1 7]
        [0xF3 0x0F 0xC2 0xC1 1] [0xF3 0x0F 0xC2 0xC1 4]
        [0x0F 0xC6 0xC1 0x1B] [0x0F 0xC6 0xC1 0xD8] [0x0F 0xC6 0xC1 0x4E]
        [0x0F 0x70 0xC1 0x1B] [0x0F 0x70 0xC1 0x92] [0x0F 0xC4 0xC1 0] [0x0F 0xC4 0xC1 6]
        [0x0F 0xC5 0xC1 1] [0x0F 0xC5 0xC1 7] [0x0F 0xD7 0xC1]
        [0x0F 0xDA 0xC1] [0x0F 0xDE 0xC1] [0x0F 0xE0 0xC1] [0x0F 0xE3 0xC1]
        [0x0F 0xE4 0xC1] [0x0F 0xEA 0xC1] [0x0F 0xEE 0xC1] [0x0F 0xF6 0xC1]
    ];

    struct Random(u64);

    impl Random {
        fn next(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) as u32
        }

        /// A number where something can go wrong, or any
        fn number(&mut self) -> u32 {
            let v = self.next() << 1 ^ self.next();
            let sign = v & 0x8000_0000;
            const SPECIAL: [u32; 16] = [
                0,
                1,
                0x7F_FFFF,
                0x80_0000,
                0x80_0001,
                ONE,
                TWO,
                HALF,
                0x3F80_0001,
                0x3F7F_FFFF,
                0x7F7F_FFFF,
                0x7F80_0000,
                0x7F80_0001,
                0x7FC0_0000,
                0x7FFF_FFFF,
                0x4F00_0000,
            ];
            match self.next() % 8 {
                0 | 1 => sign | SPECIAL[self.next() as usize % 16],
                // Near the smallest and the largest ones
                2 => v & 0x81FF_FFFF,
                3 => v | 0x7E00_0000,
                // Integers and halves
                4 => (((v as i32) >> (self.next() % 31)) as f32 / 2.0).to_bits(),
                // Of the same size
                5 | 6 => v & 0x80FF_FFFF | 0x3F00_0000,
                _ => v,
            }
        }
    }

    /// Whether two approximations agree. Each may be wrong by 1.5 / 4096, and the
    /// processors of Intel and AMD give different ones. Some give 0 for a result
    /// that is too small for a normal number.
    fn close(a: u32, b: u32) -> bool {
        let (x, y) = (f32::from_bits(a), f32::from_bits(b));
        let small = 2.0 * f32::MIN_POSITIVE;
        a == b
            || (x - y).abs() <= x.abs() * (3.1 / 4096.0)
            || (a ^ b) >> 31 == 0 && x.abs() < small && y.abs() < small
    }

    #[test]
    fn sse_is_as_on_the_host() {
        let mut random = Random(5);
        let mut cpu = p3([[0; 4]; 2], MASKED, &[]);
        let mut failures = Vec::new();
        for (code, run) in INSTRUCTIONS {
            cpu.memory.load(CODE, code);
            let mut wrong = 0;
            for _ in 0..6000 {
                let mut state = State {
                    xmm: std::array::from_fn(|_| std::array::from_fn(|_| random.number())),
                    mmx: std::array::from_fn(|_| {
                        random.number() as u64 | (random.number() as u64) << 32
                    }),
                    eax: random.number(),
                    ecx: random.number(),
                    // Any rounding and flags
                    mxcsr: MASKED | random.next() & 0xE03F,
                    flags: 0,
                };
                let before = state;
                (cpu.xmm[0], cpu.xmm[1]) = (state.xmm[0], state.xmm[1]);
                for i in 0..2 {
                    cpu.fpu.set_mmx(i, state.mmx[i as usize]);
                }
                (cpu.ax, cpu.cx, cpu.mxcsr) = (state.eax, state.ecx, state.mxcsr);
                (cpu.ip, cpu.halted) = (CODE, false);
                cpu.step();
                // SAFETY: the state is as `run` needs it.
                unsafe { run(&mut state) };
                // Only the comparisons change flags
                let compares = matches!(code[1], 0x2E | 0x2F) && code[0] == 0x0F;
                let mask = if compares { 0x8D5 } else { 0 };
                state.flags &= mask;
                if matches!(code, [0x0F, 0x52 | 0x53, _] | [0xF3, 0x0F, 0x52 | 0x53, _]) {
                    for (host, ours) in state.xmm[0].iter_mut().zip(cpu.xmm[0]) {
                        if close(*host, ours) {
                            *host = ours;
                        }
                    }
                }
                let ours = State {
                    xmm: [cpu.xmm[0], cpu.xmm[1]],
                    mmx: [cpu.fpu.mmx(0), cpu.fpu.mmx(1)],
                    eax: cpu.ax,
                    ecx: cpu.cx,
                    mxcsr: cpu.mxcsr,
                    flags: cpu.flags & mask,
                };
                assert_eq!(cpu.ip, CODE + code.len() as u32, "{code:02X?}");
                if ours != state {
                    wrong += 1;
                    if wrong == 1 {
                        failures.push(format!(
                            "{code:02X?}\nfrom {before:X?}\nhost {state:X?}\nours {ours:X?}"
                        ));
                    }
                }
            }
            if wrong != 0 {
                failures.push(format!("{wrong} wrong"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
