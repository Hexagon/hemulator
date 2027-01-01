//! What the Pentium II adds: CMOVcc, FCMOVcc, FCOMI, SYSENTER and SYSEXIT,
//! FXSAVE, 4 MB pages, global pages and CPUID

use super::tests_386_system::{flat32_with, Mem, CODE, HANDLER, IDT, PD, PT0};
use crate::cpu_8086::{ArrayMemory, Cpu8086, CpuModel};

/// Run `code` in ring 0 on a Pentium II with some registers set. #GP goes to
/// the same HLT as #UD, #NM and #PF.
fn p6_with(registers: [u32; 4], setup: impl FnOnce(&mut Mem), code: &[u8]) -> Cpu8086<Mem> {
    let mut program = Vec::new();
    // mov eax / ecx / edx / ebx, ...
    for (i, v) in registers.into_iter().enumerate() {
        program.push(0xB8 + i as u8);
        program.extend(v.to_le_bytes());
    }
    program.extend(code);
    flat32_with(
        |cpu| {
            cpu.set_model(CpuModel::IntelPentiumII);
            cpu.set_fpu_fitted(true);
            let gate = cpu.memory.r32(IDT + 6 * 8);
            let high = cpu.memory.r32(IDT + 6 * 8 + 4);
            cpu.memory.w32(IDT + 13 * 8, gate);
            cpu.memory.w32(IDT + 13 * 8 + 4, high);
            setup(&mut cpu.memory);
        },
        &program,
    )
}

fn p6(registers: [u32; 4], code: &[u8]) -> Cpu8086<Mem> {
    p6_with(registers, |_| {}, code)
}

fn faulted(cpu: &Cpu8086<Mem>) -> bool {
    cpu.ip == HANDLER + 1
}

#[test]
fn cpuid_tells_what_there_is() {
    let cpu = p6([0; 4], &[0x0F, 0xA2]);
    assert_eq!((cpu.ax, cpu.bx), (2, 0x756E_6547));
    let cpu = p6([1, 0, 0, 0], &[0x0F, 0xA2]);
    assert_eq!(cpu.ax, 0x0652);
    for (bit, there) in [
        (0, true),   // FPU
        (3, true),   // 4 MB pages
        (4, true),   // RDTSC
        (6, true),   // addresses over 4 GB
        (7, true),   // machine check
        (8, true),   // CMPXCHG8B
        (9, false),  // local APIC
        (11, true),  // SYSENTER
        (12, true),  // MTRR
        (13, true),  // global pages
        (14, true),  // machine check registers
        (15, true),  // CMOV
        (16, true),  // PAT
        (17, true),  // PSE-36
        (23, true),  // MMX
        (24, true),  // FXSAVE
        (25, false), // SSE
    ] {
        assert_eq!(cpu.dx >> bit & 1 != 0, there, "bit {bit}");
    }
    let cpu = p6([2, 0, 0, 0], &[0x0F, 0xA2]);
    assert_eq!((cpu.ax, cpu.dx), (0x0302_0101, 0x0C04_0843));
}

#[test]
fn cmov_moves_by_the_condition() {
    // cmp eax,ecx / cmovb edx,ebx / cmovae ebx,ecx
    let code = [0x39, 0xC8, 0x0F, 0x42, 0xD3, 0x0F, 0x43, 0xD9];
    let cpu = p6([1, 2, 3, 4], &code);
    assert_eq!((cpu.dx, cpu.bx), (4, 4));
    let cpu = p6([2, 1, 3, 4], &code);
    assert_eq!((cpu.dx, cpu.bx), (3, 1));
    // With 16 bits the upper half stays: cmp eax,ecx / cmovb dx,bx
    let cpu = p6(
        [1, 2, 0x1111_2222, 0x3333_4444],
        &[0x39, 0xC8, 0x66, 0x0F, 0x42, 0xD3],
    );
    assert_eq!(cpu.dx, 0x1111_4444);
}

#[test]
fn older_processors_do_not_have_the_instructions() {
    for code in [
        &[0x0Fu8, 0x42, 0xD3] as &[u8],  // cmovb edx,ebx
        &[0x0F, 0x34],                   // sysenter
        &[0x0F, 0xAE, 0x05, 0, 0, 2, 0], // fxsave [20000h]
        &[0xDB, 0xF1],                   // fcomi st,st(1)
        &[0xDA, 0xC1],                   // fcmovb st,st(1)
    ] {
        let cpu = flat32_with(
            |cpu| {
                cpu.set_model(CpuModel::IntelPentiumMMX);
                cpu.set_fpu_fitted(true);
            },
            code,
        );
        assert!(faulted(&cpu), "{code:02X?}");
    }
}

/// CS of SYSENTER = 08h: wrmsr / the same for ESP and EIP
fn sysenter_registers(cs: u32) -> Vec<u8> {
    let mut code = vec![0x31, 0xD2]; // xor edx,edx
    for (msr, v) in [(0x174u32, cs), (0x175, 0x7_0000), (0x176, 0x4_0000)] {
        code.push(0xB9); // mov ecx,...
        code.extend(msr.to_le_bytes());
        code.push(0xB8); // mov eax,...
        code.extend(v.to_le_bytes());
        code.extend([0x0F, 0x30]);
    }
    code
}

#[test]
fn sysenter_goes_to_ring_0_and_sysexit_back() {
    let mut code = sysenter_registers(8);
    code.extend([0xFB, 0x0F, 0x34]); // sti / sysenter
    let cpu = p6_with([0; 4], |memory| memory.load(0x4_0000, &[0xF4]), &code);
    assert_eq!((cpu.ip, cpu.sp), (0x4_0001, 0x7_0000));
    assert_eq!((cpu.cs, cpu.ss, cpu.cpl()), (8, 0x10, 0));
    assert_eq!(cpu.flags & 0x200, 0, "interrupts are off");
    // sysexit with ECX = stack and EDX = address, where HLT is not allowed
    let mut code = sysenter_registers(8);
    code.push(0xB9);
    code.extend(0x5_0000u32.to_le_bytes());
    code.push(0xBA);
    code.extend(0x3_1000u32.to_le_bytes());
    code.extend([0x0F, 0x35]);
    let mut cpu = flat32_with(
        |cpu| {
            cpu.set_model(CpuModel::IntelPentiumII);
            // Stays there: jmp $
            cpu.memory.load(0x3_1000, &[0xEB, 0xFE]);
        },
        &[0xF4],
    );
    cpu.memory.load(CODE + 16, &code);
    (cpu.ip, cpu.halted) = (CODE + 16, false);
    for _ in 0..30 {
        cpu.step();
    }
    assert_eq!((cpu.ip, cpu.sp), (0x3_1000, 0x5_0000));
    assert_eq!((cpu.cs, cpu.ss, cpu.cpl()), (0x1B, 0x23, 3));
}

#[test]
fn sysenter_needs_its_code_segment() {
    let mut code = sysenter_registers(0);
    code.extend([0x0F, 0x34]);
    let cpu = p6([0; 4], &code);
    assert!(faulted(&cpu));
    assert_eq!(cpu.memory.r32(cpu.sp), 0, "#GP(0)");
}

#[test]
fn fcomi_sets_the_flags() {
    for (a, b, flags) in [
        (2.0f64, 1.0f64, 0),
        (1.0, 2.0, 0x01),
        (1.0, 1.0, 0x40),
        (f64::NAN, 1.0, 0x45),
    ] {
        for (compare, pops) in [
            ([0xDB, 0xF1], 0),
            ([0xDB, 0xE9], 0),
            ([0xDF, 0xF1], 1),
            ([0xDF, 0xE9], 1),
        ] {
            let mut code = vec![0xDB, 0xE3, 0xDD, 0x05, 8, 0, 2, 0, 0xDD, 0x05, 0, 0, 2, 0];
            // cmp al,1 with AL = 80h, for OF and AF; then the comparison
            code.extend([0x3C, 0x01]);
            code.extend(compare);
            let cpu = p6_with(
                [0x80, 0, 0, 0],
                |memory| {
                    memory.load(0x2_0000, &a.to_le_bytes());
                    memory.load(0x2_0008, &b.to_le_bytes());
                },
                &code,
            );
            assert_eq!(cpu.flags & 0x8D5, flags, "{a} {b} {compare:02X?}");
            assert_eq!(cpu.fpu().status_word() >> 11 & 7, 6 + pops);
        }
    }
}

#[test]
fn fcmov_moves_by_the_condition() {
    // fninit / fld1 / fldz / cmp eax,ecx / fcmovb st,st(1) or fcmovnb
    for (opcode, a, moved) in [
        (0xDA, 1, true),
        (0xDA, 3, false),
        (0xDB, 1, false),
        (0xDB, 3, true),
    ] {
        let code = [0xDB, 0xE3, 0xD9, 0xE8, 0xD9, 0xEE, 0x39, 0xC8, opcode, 0xC1];
        let cpu = p6([a, 2, 0, 0], &code);
        let top = cpu.fpu().st(0).unwrap();
        assert_eq!(top == cpu.fpu().st(1).unwrap(), moved, "{opcode:X} {a}");
    }
    // An empty register is a stack fault, also if nothing moves
    for a in [1, 3] {
        let cpu = p6(
            [a, 2, 0, 0],
            &[0xDB, 0xE3, 0xD9, 0xE8, 0x39, 0xC8, 0xDA, 0xC1],
        );
        assert_eq!(cpu.fpu().status_word(), 0x3841);
        assert_eq!(cpu.fpu().tag_word(), 0xBFFF);
    }
}

#[test]
fn fxsave_keeps_everything_that_fxrstor_brings_back() {
    // fninit / fldpi / fld1 / fxsave [20000h] / fninit / fxrstor [20000h] /
    // fxsave [20200h]
    let cpu = p6_with(
        [0; 4],
        |memory| memory.load(0x2_0018, &[0xAA; 8]),
        &[
            0xDB, 0xE3, 0xD9, 0xEB, 0xD9, 0xE8, 0x0F, 0xAE, 0x05, 0, 0, 2, 0, 0xDB, 0xE3, 0x0F,
            0xAE, 0x0D, 0, 0, 2, 0, 0x0F, 0xAE, 0x05, 0, 2, 2, 0,
        ],
    );
    assert!(!faulted(&cpu));
    let bytes = |at: u32, n: u32| (0..n).map(|i| cpu.memory.r8(at + i)).collect::<Vec<_>>();
    assert_eq!(bytes(0x2_0000, 24), bytes(0x2_0200, 24));
    assert_eq!(bytes(0x2_0020, 128), bytes(0x2_0220, 128));
    // Control word, status word with TOP = 6, two registers in use
    assert_eq!(bytes(0x2_0000, 5), [0x7F, 0x03, 0, 0x30, 0xC0]);
    // ST(0) = 1, ST(1) = pi
    assert_eq!(bytes(0x2_0020, 10), [0, 0, 0, 0, 0, 0, 0, 0x80, 0xFF, 0x3F]);
    assert_eq!(cpu.memory.r32(0x2_0034), 0xC90F_DAA2);
    assert_eq!(bytes(0x2_0018, 8), [0xAA; 8], "MXCSR came with SSE");
    // Not on 16 bytes
    let cpu = p6([0; 4], &[0x0F, 0xAE, 0x05, 8, 0, 2, 0]);
    assert!(faulted(&cpu));
}

#[test]
fn rdpmc_and_ud2() {
    // wrmsr C2h / rdmsr / mov ebx,eax / mov ecx,1 / mov eax,ecx / rdpmc. The counter does not
    // keep the value, which tells Linux that there is none.
    let code = [
        0x0F, 0x30, 0x0F, 0x32, 0x89, 0xC3, 0xB9, 1, 0, 0, 0, 0x89, 0xC8, 0x0F, 0x33,
    ];
    let cpu = p6([1234, 0xC2, 0x5605, 7], &code);
    assert_eq!((cpu.ax, cpu.bx, cpu.dx), (0, 0, 0));
    assert!(faulted(&p6([0, 2, 0, 0], &[0x0F, 0x33])));
    assert!(faulted(&p6([0; 4], &[0x0F, 0x0B])));
}

/// Page directory with 0 to 4 MB mapped by a table, 4 to 8 MB by one entry to
/// the same memory
fn large_pages(memory: &mut Mem) {
    memory.w32(PD, PT0 | 7);
    memory.w32(PD + 4, 0x87);
    for i in 0..0x200 {
        memory.w32(PT0 + 4 * i, i << 12 | 7);
    }
}

/// mov cr4,eax / mov eax,PD / mov cr3,eax / PG on
fn paging_on() -> Vec<u8> {
    let mut code = vec![0x0F, 0x22, 0xE0, 0xB8];
    code.extend(PD.to_le_bytes());
    code.extend([
        0x0F, 0x22, 0xD8, 0x0F, 0x20, 0xC0, 0x0D, 0, 0, 0, 0x80, 0x0F, 0x22, 0xC0,
    ]);
    code
}

#[test]
fn a_page_can_have_4_mb() {
    let mut code = paging_on();
    // mov ebx,[420004h]
    code.extend([0x8B, 0x1D, 4, 0, 0x42, 0]);
    let read = code.len();
    // mov dword [421008h],ecx
    code.extend([0x89, 0x0D, 8, 0x10, 0x42, 0]);
    let setup = |memory: &mut Mem| {
        large_pages(memory);
        memory.w32(0x2_0004, 0x1234_5678);
    };
    let cpu = p6_with([0x10, 77, 0, 0], setup, &code[..read]);
    assert_eq!(cpu.bx, 0x1234_5678);
    assert_eq!(cpu.memory.r32(PD + 4), 0xA7, "accessed");
    assert_eq!(cpu.debug_translate(0x4A_BCDE), Some(0xA_BCDE));
    let cpu = p6_with([0x10, 77, 0, 0], setup, &code);
    assert_eq!(cpu.memory.r32(0x2_1008), 77);
    assert_eq!(cpu.memory.r32(PD + 4), 0xE7, "accessed and dirty");
    // Without CR4.PSE the entry leads to a table at 0, which is empty
    let cpu = p6_with([0, 77, 0, 0], setup, &code);
    assert!(faulted(&cpu));
}

#[test]
fn invlpg_drops_all_of_a_large_page() {
    let mut code = paging_on();
    // mov ebx,[420000h] / mov edx,[430000h] / mov dword [PD+4],0 /
    // invlpg [400000h] / mov ebx,[420000h]
    code.extend([
        0x8B, 0x1D, 0, 0, 0x42, 0, 0x8B, 0x15, 0, 0, 0x43, 0, 0xC7, 0x05,
    ]);
    code.extend((PD + 4).to_le_bytes());
    code.extend([0; 4]);
    code.extend([0x0F, 0x01, 0x3D, 0, 0, 0x40, 0, 0x8B, 0x1D, 0, 0, 0x42, 0]);
    let cpu = p6_with([0x10, 0, 0, 0], large_pages, &code);
    assert!(faulted(&cpu));
    assert_eq!(cpu.cr2, 0x42_0000);
}

#[test]
fn global_pages_stay_when_cr3_is_written() {
    for (cr4, stays) in [(0x80, true), (0, false)] {
        let mut code = paging_on();
        // mov ebx,[20000h] / mov dword [PT0+80h],0 / mov eax,cr3 /
        // mov cr3,eax / mov ebx,[20000h]
        code.extend([0x8B, 0x1D, 0, 0, 2, 0, 0xC7, 0x05]);
        code.extend((PT0 + 0x80).to_le_bytes());
        code.extend([0; 4]);
        code.extend([0x0F, 0x20, 0xD8, 0x0F, 0x22, 0xD8, 0x8B, 0x1D, 0, 0, 2, 0]);
        let mut again = code.clone();
        let setup = |memory: &mut Mem| {
            large_pages(memory);
            memory.w32(PT0 + 0x80, 0x2_0107);
        };
        let cpu = p6_with([cr4, 0, 0, 0], setup, &code);
        assert_eq!(!faulted(&cpu), stays, "CR4 {cr4:X}");
        // A change of CR4.PGE drops them: xor eax,eax / mov cr4,eax / read
        again.extend([0x31, 0xC0, 0x0F, 0x22, 0xE0, 0x8B, 0x1D, 0, 0, 2, 0]);
        assert!(faulted(&p6_with([cr4, 0, 0, 0], setup, &again)));
    }
}

#[test]
fn cr4_has_the_bits_of_the_pentium_ii() {
    let write = [0x0F, 0x22, 0xE0];
    assert_eq!(p6([0x3FF, 0, 0, 0], &write).cr4, 0x3FF);
    // The exceptions of SSE
    let cpu = p6([0x400, 0, 0, 0], &write);
    assert!(faulted(&cpu));
    assert_eq!(cpu.cr4, 0);
}

#[test]
fn hints_do_nothing() {
    // 0F 18 to 0F 1F with an address that is not there / inc eax
    for opcode in 0x18..=0x1F {
        let cpu = p6([0; 4], &[0x0F, opcode, 0x84, 0x05, 0, 0, 0, 0xF0, 0x40]);
        assert!(!faulted(&cpu));
        assert_eq!(cpu.ax, 1, "{opcode:X}");
    }
}

#[test]
fn model_specific_registers() {
    let rdmsr = [0x0F, 0x32];
    let read = |msr: u32| {
        let cpu = p6([0, msr, 0, 0], &rdmsr);
        (cpu.dx, cpu.ax)
    };
    // The local APIC is off
    assert_eq!(read(0x1B), (0, 0xFEE0_0100));
    assert_eq!(read(0xFE), (0, 0x508));
    assert_eq!(read(0x277), (0x0007_0406, 0x0007_0406));
    assert_eq!(read(0x179), (0, 0x105));
    // wrmsr / rdmsr
    let write = |msr: u32, low: u32| {
        let cpu = p6([low, msr, 0, 0], &[0x0F, 0x30, 0x31, 0xC0, 0x0F, 0x32]);
        (!faulted(&cpu)).then_some(cpu.ax)
    };
    assert_eq!(write(0x2FF, 0xC06), Some(0xC06), "MTRRs on");
    assert_eq!(write(0x277, 0x0105_0406), Some(0x0105_0406));
    assert_eq!(write(0x277, 0x0205_0406), None, "no such memory type");
    assert_eq!(write(0xFE, 0x508), None, "read only");
    assert_eq!(write(0x401, 0), Some(0));
    assert_eq!(write(0x401, 1), None, "only to clear it");
}

#[test]
fn memory_types_of_the_bios() {
    const MB: u32 = 1 << 20;
    let types = |ram, model| {
        let mut cpu = Cpu8086::with_model(ArrayMemory::new(), model);
        cpu.set_up_memory_types(ram);
        cpu.memory_types()
    };
    let read = |ram| types(ram, CpuModel::IntelPentiumII).unwrap();
    let all = read(128 * MB);
    assert_eq!(all[..4], [0xC00, 6, 0xF_F800_0800, 0]);
    assert_eq!(all[28], 0x0007_0406_0007_0406);
    assert_eq!(read(1024 * MB)[1..4], [6, 0xF_C000_0800, 0]);
    // Two are left for the system when six have the memory.
    let all = read(1008 * MB);
    assert_eq!(all[11..14], [0x3E00_0006, 0xF_FF00_0800, 0]);
    assert_eq!(types(64 * MB, CpuModel::IntelPentiumMMX), None);
}

/// A save state from before the BIOS set them up has none, which means that they are off.
#[test]
fn memory_types_of_the_last_system_go_away() {
    let mut cpu = Cpu8086::with_model(ArrayMemory::new(), CpuModel::IntelPentiumII);
    let off = cpu.memory_types().unwrap();
    assert!(off[..28].iter().all(|v| *v == 0));
    assert_eq!(off[28], 0x0007_0406_0007_0406);
    cpu.set_up_memory_types(64 << 20);
    let first = cpu.memory_types();
    // Every range, and the PAT
    cpu.set_memory_types(&[1; 29]);
    cpu.set_up_memory_types(64 << 20);
    assert_eq!(cpu.memory_types(), first);
}

/// Entries of 64 bits: the first 2 MB by a table, the next 2 MB by one entry to
/// the same memory, and 6 MB as a page at 4 GB
fn long_entries(memory: &mut Mem) {
    let table = 0x1C_0000;
    memory.w32(PD, 0x1C_1000 | 1);
    for i in 0..0x200 {
        memory.w32(table + 8 * i, i << 12 | 7);
    }
    memory.w32(0x1C_1000, table | 7);
    memory.w32(0x1C_1008, 0x87);
    memory.w32(0x1C_1018, 0x87);
    memory.w32(0x1C_101C, 1);
}

#[test]
fn entries_of_64_bits() {
    let mut code = paging_on();
    // mov ebx,[220004h] / mov dword [221008h],ecx
    code.extend([0x8B, 0x1D, 4, 0, 0x22, 0, 0x89, 0x0D, 8, 0x10, 0x22, 0]);
    let setup = |memory: &mut Mem| {
        long_entries(memory);
        memory.w32(0x2_0004, 0x1234_5678);
    };
    let cpu = p6_with([0x20, 77, 0, 0], setup, &code);
    assert!(!faulted(&cpu));
    assert_eq!((cpu.bx, cpu.memory.r32(0x2_1008)), (0x1234_5678, 77));
    assert_eq!(cpu.memory.r32(0x1C_1008), 0xE7, "accessed and dirty");
    assert_eq!(cpu.memory.r32(0x1C_0080), 0x1_0027, "the page of the code");
    assert_eq!(cpu.debug_translate(0x2A_BCDE), Some(0xA_BCDE));
    // Not there, and above all memory
    assert_eq!(cpu.debug_translate(0x40_0000), None);
    assert_eq!(cpu.debug_translate(0x60_0123), Some(0xFEFF_F123));
    assert_eq!(cpu.debug_translate(0x4000_0000), None);
    // The pointers are read when CR3 is written, so this changes nothing yet:
    // mov dword [PD],0 / invlpg [220000h] / mov edx,[220004h]
    let mut program = code.clone();
    program.extend([0xC7, 0x05]);
    program.extend(PD.to_le_bytes());
    program.extend([
        0, 0, 0, 0, 0x0F, 0x01, 0x3D, 0, 0, 0x22, 0, 0x8B, 0x15, 4, 0, 0x22, 0,
    ]);
    let cpu = p6_with([0x20, 77, 0, 0], setup, &program);
    assert!(!faulted(&cpu));
    assert_eq!(cpu.dx, 0x1234_5678);
    // A pointer with bits that have to be 0: #GP
    let broken = |memory: &mut Mem| {
        long_entries(memory);
        memory.w32(PD + 8, 3);
    };
    assert!(faulted(&p6_with([0x20, 77, 0, 0], broken, &code)));
}

#[test]
fn a_large_page_can_be_above_4_gb() {
    let setup = |memory: &mut Mem| {
        large_pages(memory);
        // Bit 32 of the address
        memory.w32(PD + 8, 0x2087);
    };
    let cpu = p6_with([0x10, 0, 0, 0], setup, &paging_on());
    assert_eq!(cpu.debug_translate(0x80_0123), Some(0xFEFF_F123));
    assert_eq!(cpu.debug_translate(0x40_0123), Some(0x123));
}
