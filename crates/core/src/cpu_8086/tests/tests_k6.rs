//! What the AMD K6-2 has: 3DNow!, SYSCALL and SYSRET, and what CPUID says. The
//! expected results are from AMD's 3DNow! Technology Manual.

use super::tests_386_system::{flat32_with, Mem, HANDLER, IDT};
use crate::cpu_8086::k6::{is_operation, operate};
use crate::cpu_8086::{Cpu8086, CpuModel};

/// Run `code` in ring 0 on a K6-2. #GP goes to the HLT after that of #UD.
fn k6_with(setup: impl FnOnce(&mut Cpu8086<Mem>), code: &[u8]) -> Cpu8086<Mem> {
    flat32_with(
        |cpu| {
            cpu.set_model(CpuModel::AmdK62);
            cpu.set_fpu_fitted(true);
            let gate = cpu.memory.r32(IDT + 6 * 8);
            let high = cpu.memory.r32(IDT + 6 * 8 + 4);
            cpu.memory.w32(IDT + 13 * 8, gate + 0x100);
            cpu.memory.w32(IDT + 13 * 8 + 4, high);
            cpu.memory.load(HANDLER + 0x100, &[0xF4]);
            setup(cpu);
        },
        code,
    )
}

fn undefined(cpu: &Cpu8086<Mem>) -> bool {
    cpu.ip == HANDLER + 1
}

fn pair(low: f32, high: f32) -> u64 {
    low.to_bits() as u64 | (high.to_bits() as u64) << 32
}

fn numbers(v: u64) -> (f32, f32) {
    (f32::from_bits(v as u32), f32::from_bits((v >> 32) as u32))
}

fn of_pairs(op: u8, a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    numbers(operate(op, pair(a.0, a.1), pair(b.0, b.1)))
}

/// The low number of the result
fn of(op: u8, a: f32, b: f32) -> f32 {
    of_pairs(op, (a, 0.0), (b, 0.0)).0
}

#[test]
fn cpuid_is_that_of_a_k6_2() {
    let cpuid = |function: u32| {
        let mut code = vec![0xB8];
        code.extend(function.to_le_bytes());
        code.extend([0x0F, 0xA2]);
        let cpu = k6_with(|_| {}, &code);
        [cpu.ax, cpu.bx, cpu.cx, cpu.dx]
    };
    assert_eq!(cpuid(0), [1, 0x6874_7541, 0x444D_4163, 0x6974_6E65]);
    // The real one also has VME and DE, bits 1 and 2
    assert_eq!(cpuid(1), [0x058C, 0, 0, 0x0080_21BF & !6]);
    assert_eq!(cpuid(0x8000_0000)[0], 0x8000_0005);
    assert_eq!(cpuid(0x8000_0001), [0x068C, 0, 0, 0x8080_29BF & !6]);
    let name: Vec<u8> = (0x8000_0002..=0x8000_0004)
        .flat_map(cpuid)
        .flat_map(u32::to_le_bytes)
        .collect();
    assert_eq!(name[..22], *b"AMD-K6(tm)-2 Processor");
    assert!(name[22..].iter().all(|b| *b == 0));
    assert_eq!(
        cpuid(0x8000_0005)[1..],
        [0x0280_0140, 0x2002_0220, 0x2002_0220]
    );
}

#[test]
fn numbers_are_calculated_in_pairs() {
    let (a, b) = ((3.0, -8.0), (0.5, 2.0));
    assert_eq!(of_pairs(0x9E, a, b), (3.5, -6.0)); // PFADD
    assert_eq!(of_pairs(0x9A, a, b), (2.5, -10.0)); // PFSUB
    assert_eq!(of_pairs(0xAA, a, b), (-2.5, 10.0)); // PFSUBR
    assert_eq!(of_pairs(0xB4, a, b), (1.5, -16.0)); // PFMUL
    assert_eq!(of_pairs(0xAE, a, b), (-5.0, 2.5)); // PFACC
    assert_eq!(of_pairs(0x94, a, b), (0.5, -8.0)); // PFMIN
    assert_eq!(of_pairs(0xA4, a, b), (3.0, 2.0)); // PFMAX
    let compare = |op, a: (f32, f32), b: (f32, f32)| operate(op, pair(a.0, a.1), pair(b.0, b.1));
    let (low, high) = (0xFFFF_FFFFu64, 0xFFFF_FFFFu64 << 32);
    assert_eq!(compare(0x90, a, (3.0, 1.0)), low); // PFCMPGE
    assert_eq!(compare(0xA0, (3.0, 2.0), (3.0, 1.0)), high); // PFCMPGT
    assert_eq!(compare(0xB0, (0.0, 2.0), (-0.0, 1.0)), low); // PFCMPEQ
}

#[test]
fn results_stay_within_the_limits() {
    let (most, least) = (f32::MAX, f32::MIN_POSITIVE);
    assert_eq!(of(0x9E, most, most), most);
    assert_eq!(of(0xB4, -most, 2.0), -most);
    let bits = |op, a, b| of(op, a, b).to_bits();
    let minus = (-0.0f32).to_bits();
    // Too small, with the sign
    assert_eq!(bits(0xB4, least, 0.5), 0);
    assert_eq!(bits(0xB4, least, -0.5), minus);
    // A number that is too small already
    assert_eq!(bits(0x9E, f32::from_bits(1), 0.0), 0);
    // Nothing left: the sign of the first number
    assert_eq!(bits(0x9E, -5.0, 5.0), minus);
    assert_eq!(bits(0x9A, 5.0, 5.0), 0);
    assert_eq!(bits(0xAA, -5.0, -5.0), minus);
    assert_eq!(bits(0x9E, -0.0, -0.0), minus);
    // PFMIN and PFMAX only give a positive zero
    assert_eq!(bits(0x94, -0.0, 7.0), 0);
    assert_eq!(bits(0xA4, -0.0, -0.0), 0);
}

#[test]
fn integers_are_cut_down() {
    let convert = |op, v: u32| operate(op, 0, v as u64) as u32;
    // PI2FD
    for (from, to) in [
        (0, 0.0),
        (-7, -7.0),
        (0x0100_0001, 16_777_216.0),
        (0x7FFF_FFFF, 2_147_483_520.0),
        (-0x7FFF_FFFF, -2_147_483_520.0),
        (i32::MIN, -2_147_483_648.0),
    ] {
        assert_eq!(f32::from_bits(convert(0x0D, from as u32)), to, "{from}");
    }
    // PF2ID
    for (from, to) in [
        (1.99, 1),
        (-1.99, -1),
        (-0.5, 0),
        (3e9, i32::MAX),
        (-3e9, i32::MIN),
        (2_147_483_648.0, i32::MAX),
    ] {
        assert_eq!(convert(0x1D, f32::to_bits(from)) as i32, to, "{from}");
    }
}

/// 14 bits of 1/x and 15 of 1/sqrt(x), and one more step for all 24. AMD says that
/// 99% and 87% of them are the nearest number then, and the others the next one. The
/// processor seems to keep more than 24 bits between the steps, which AMD did not
/// publish. Here 74% and 71% are the nearest, and a few square roots are off by two.
#[test]
fn estimates_are_refined() {
    let mut exact = [0; 2];
    let count = 100_000u32;
    for i in 0..count {
        let bits = 0x2000_0000 + i.wrapping_mul(0x2_9A57) % 0x4000_0000;
        let x = f32::from_bits(bits);
        let both = pair(x, x);
        let near = |v: u32, right: f64, bits: i32| {
            (f64::from(f32::from_bits(v)) / right - 1.0).abs() < 2f64.powi(-bits)
        };
        let last_bits = |v: u64, right: f64| (v as u32).abs_diff((right as f32).to_bits());

        let right = 1.0 / f64::from(x);
        let first = operate(0x96, 0, both);
        assert!(near(first as u32, right, 14), "1/{x}");
        assert_eq!(first >> 32, first & 0xFFFF_FFFF);
        let refined = operate(0xB6, operate(0xA6, both, first), first);
        let off = last_bits(refined, right);
        assert!(off <= 1, "1/{x} is {off} off");
        exact[0] += (off == 0) as u32;

        let right = f64::from(x).sqrt().recip();
        let first = operate(0x97, 0, both);
        assert!(near(first as u32, right, 15), "1/sqrt({x})");
        let square = operate(0xB4, first, first);
        let refined = operate(0xB6, operate(0xA7, both, square), first);
        let off = last_bits(refined, right);
        assert!(off <= 2, "1/sqrt({x}) is {off} off");
        exact[1] += (off == 0) as u32;
    }
    assert!(exact[0] > count / 100 * 70, "{exact:?}");
    assert!(exact[1] > count / 100 * 70, "{exact:?}");
    // Zero, and a negative number
    assert_eq!(of(0x96, 0.0, 0.0), f32::MAX);
    assert_eq!(of(0x96, 0.0, -0.0), f32::MIN);
    assert_eq!(of(0x96, 0.0, -4.0), -0.25);
    assert_eq!(of(0x97, 0.0, -4.0), -0.5);
    assert_eq!(of(0x97, 0.0, 0.0), f32::MAX);
}

/// The pictures in the manual
#[test]
fn integer_instructions_round() {
    let average = operate(0xBF, 0xFF00_FF10_0144_F7A8, 0xFFFF_010F_0070_079A);
    assert_eq!(average, 0xFF80_8010_015A_7FA1);
    let product = operate(0xB7, 0x8807_EC22_7FFE_FFFF, 0xD250_5321_7007_FFFF);
    assert_eq!(product, 0x1569_F98C_3803_0000);
}

#[test]
fn programs_use_3dnow() {
    let setup = |cpu: &mut Cpu8086<Mem>| {
        cpu.fpu.set_mmx(1, pair(1.5, 4.0));
        cpu.memory.w32(0x2_0000, 2f32.to_bits());
        cpu.memory.w32(0x2_0004, 0.25f32.to_bits());
    };
    let code = [
        0x0F, 0x0D, 0x05, 0, 0, 2, 0, // prefetch [20000h]
        0x0F, 0x0F, 0x0D, 0, 0, 2, 0, 0xB4, // pfmul mm1,[20000h]
        0x0F, 0x0F, 0xD1, 0x9E, // pfadd mm2,mm1
        0x90,
    ];
    let cpu = k6_with(setup, &code);
    assert!(!undefined(&cpu));
    assert_eq!(numbers(cpu.fpu.mmx(1)), (3.0, 1.0));
    assert_eq!(cpu.fpu.mmx(2), cpu.fpu.mmx(1));
    // FEMMS leaves an empty FPU: femms / fld1 / fnstsw ax
    let cpu = k6_with(setup, &[0x0F, 0x0E, 0xD9, 0xE8, 0xDF, 0xE0]);
    assert_eq!(cpu.ax as u16 & 0x7F, 0);
}

#[test]
fn other_instructions_are_undefined() {
    for code in [
        &[0x0Fu8, 0x0F, 0xC1, 0x8A] as &[u8], // pfnacc, of the Athlon
        &[0x0F, 0x0F, 0xC1, 0xBB],            // pswapd, of the Athlon
        &[0x0F, 0x0D, 0xC1],                  // prefetch eax
        &[0x0F, 0x05],                        // syscall without EFER
        &[0x0F, 0x07],                        // sysret without EFER
        &[0x0F, 0x42, 0xD3],                  // cmovb, of the Pentium II
        &[0x0F, 0x58, 0xC1],                  // addps, of the Pentium III
    ] {
        assert!(undefined(&k6_with(|_| {}, code)), "{code:02X?}");
    }
    for code in [&[0x0Fu8, 0x0F, 0xC1, 0x9E] as &[u8], &[0x0F, 0x0E]] {
        for model in [CpuModel::IntelPentiumMMX, CpuModel::IntelPentiumIII] {
            let cpu = k6_with(|cpu| cpu.set_model(model), code);
            assert!(undefined(&cpu), "{model:?} {code:02X?}");
        }
        // With CR0.EM: mov eax,cr0 / or al,4 / mov cr0,eax
        let emulated = [&[0x0F, 0x20, 0xC0, 0x0C, 4, 0x0F, 0x22, 0xC0], code].concat();
        assert!(undefined(&k6_with(|_| {}, &emulated)), "{code:02X?}");
    }
    assert_eq!((0..=255).filter(|op| is_operation(*op)).count(), 19);
}

/// EFER = 1 and STAR = SYSCALL to 08h:40000h, SYSRET to 18h
fn system_calls() -> Vec<u8> {
    let mut code = Vec::new();
    for (msr, low, high) in [
        (0xC000_0080u32, 1u32, 0u32),
        (0xC000_0081, 0x4_0000, 0x0018_0008),
    ] {
        for (instruction, v) in [(0xB9, msr), (0xB8, low), (0xBA, high)] {
            code.push(instruction);
            code.extend(v.to_le_bytes());
        }
        code.extend([0x0F, 0x30]);
    }
    code
}

#[test]
fn syscall_goes_to_ring_0_and_sysret_back() {
    let mut code = system_calls();
    code.extend([0xFB, 0x0F, 0x05]); // sti / syscall
    let after = 0x1_0000 + 16 + code.len() as u32;
    let cpu = k6_with(|cpu| cpu.memory.load(0x4_0000, &[0xF4]), &code);
    assert_eq!((cpu.ip, cpu.cx, cpu.sp), (0x4_0001, after, 0x9_0000));
    assert_eq!((cpu.cs, cpu.ss, cpu.cpl()), (8, 0x10, 0));
    assert_eq!(cpu.flags & 0x200, 0, "interrupts are off");

    let mut code = system_calls();
    code.push(0xB9); // mov ecx,31000h
    code.extend(0x3_1000u32.to_le_bytes());
    code.extend([0x0F, 0x07]); // sysret
    let mut cpu = k6_with(
        // Stays there: jmp $
        |cpu| cpu.memory.load(0x3_1000, &[0xEB, 0xFE]),
        &[0xF4],
    );
    cpu.memory.load(0x5_0000, &code);
    cpu.halted = false;
    cpu.ip = 0x5_0000;
    for _ in 0..20 {
        cpu.step();
    }
    assert_eq!((cpu.ip, cpu.sp), (0x3_1000, 0x9_0000));
    assert_eq!((cpu.cs, cpu.ss, cpu.cpl()), (0x1B, 0x23, 3));
    assert_ne!(cpu.flags & 0x200, 0, "interrupts are on");
}

/// Global pages: mov eax,80h / mov cr4,eax. PAE is not there: mov eax,20h
#[test]
fn cr4_has_global_pages_but_no_pae() {
    let cr4 = |v: u8| k6_with(|_| {}, &[0xB8, v, 0, 0, 0, 0x0F, 0x22, 0xE0]);
    assert_eq!(cr4(0x80).cr4, 0x80);
    assert_eq!(cr4(0x20).ip, HANDLER + 0x101);
}
