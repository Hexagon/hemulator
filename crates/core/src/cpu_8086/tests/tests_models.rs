//! What differs between the models, and debug exceptions

use crate::cpu_8086::*;

/// A CPU at 0100:0000 with its stack at 0200:0100. Interrupt vector n points
/// to 0300:00nn.
fn cpu_with(model: CpuModel, program: &[u8]) -> Cpu8086<ArrayMemory> {
    let mut memory = ArrayMemory::new();
    memory.load_program(0x1000, program);
    for n in 0..32 {
        memory.load_program(n * 4, &[n as u8, 0, 0, 3]);
    }
    let mut cpu = Cpu8086::with_model(memory, model);
    (cpu.cs, cpu.ip) = (0x100, 0);
    (cpu.ss, cpu.sp) = (0x200, 0x100);
    cpu
}

/// The word `n` words from the top of the stack
fn stack(cpu: &Cpu8086<ArrayMemory>, n: u32) -> u16 {
    cpu.memory
        .read_u16(((cpu.ss as u32) << 4) + (cpu.sp & 0xFFFF) + 2 * n)
}

/// The number of the interrupt whose handler comes next
fn vector(cpu: &Cpu8086<ArrayMemory>) -> Option<u32> {
    (cpu.cs == 0x300).then_some(cpu.ip)
}

/// How programs find out which processor they run on: bits 12-15 of the flags
#[test]
fn upper_flags_tell_the_model() {
    for (model, cleared, set) in [
        (CpuModel::Intel8086, 0xF002, 0xF002),
        (CpuModel::Intel80188, 0xF002, 0xF002),
        (CpuModel::Intel80286, 0x0002, 0x0002),
        (CpuModel::Intel80386, 0x0002, 0x7002),
        (CpuModel::IntelPentium, 0x0002, 0x7002),
    ] {
        // POPF, PUSHF, POPF, PUSHF
        let mut cpu = cpu_with(model, &[0x9D, 0x9C, 0x9D, 0x9C]);
        cpu.sp = 0xFC;
        cpu.memory.write_u16(0x20FC, 0x0000);
        cpu.step();
        cpu.step();
        assert_eq!(stack(&cpu, 0), cleared, "{model:?}");
        cpu.memory.write_u16(0x20FC, 0xF000);
        cpu.step();
        cpu.step();
        assert_eq!(stack(&cpu, 0), set, "{model:?}");
    }
}

#[test]
fn iret_treats_the_flags_as_popf_does() {
    for (model, expected) in [
        (CpuModel::Intel8088, 0xFFD7),
        (CpuModel::Intel80286, 0x0FD7),
        (CpuModel::Intel80386, 0x7FD7),
    ] {
        let mut cpu = cpu_with(model, &[0xCF]);
        cpu.memory.write_u16(0x2104, 0xFFFF);
        cpu.step();
        assert_eq!(cpu.flags, expected, "{model:?}");
    }
}

#[test]
fn push_sp_stores_the_new_value_until_the_80188() {
    for program in [&[0x54u8][..], &[0xFF, 0xF4]] {
        for (model, expected) in [
            (CpuModel::Intel8086, 0xFE),
            (CpuModel::Intel80186, 0xFE),
            (CpuModel::Intel80286, 0x100),
            (CpuModel::Intel80486, 0x100),
        ] {
            let mut cpu = cpu_with(model, program);
            cpu.step();
            assert_eq!(stack(&cpu, 0), expected, "{model:?}");
        }
    }
}

#[test]
fn divide_error_returns_to_the_next_instruction_until_the_80188() {
    for (model, expected) in [
        (CpuModel::Intel8088, 2),
        (CpuModel::Intel80286, 0),
        (CpuModel::Intel80386, 0),
    ] {
        let mut cpu = cpu_with(model, &[0xF6, 0xF3]); // DIV BL
        cpu.step();
        assert_eq!(vector(&cpu), Some(0));
        assert_eq!(stack(&cpu, 0), expected, "{model:?}");
    }
}

#[test]
fn idiv_can_give_the_lowest_number_from_the_80286() {
    for (model, is_error) in [(CpuModel::Intel8088, true), (CpuModel::Intel80286, false)] {
        let mut cpu = cpu_with(model, &[0xF6, 0xFB]); // IDIV BL
        cpu.ax = 0xFF80;
        cpu.bx = 1;
        cpu.step();
        assert_eq!(vector(&cpu).is_some(), is_error, "{model:?}");
    }
}

#[test]
fn the_8086_has_other_names_for_some_opcodes() {
    let run = |program: &[u8]| {
        let mut cpu = cpu_with(CpuModel::Intel8086, program);
        cpu.memory.write_u16(0x2100, 0x1234);
        cpu.memory.write_u16(0x2102, 0x0567);
        cpu.step();
        (cpu.cs, cpu.ip, cpu.sp)
    };
    assert_eq!(run(&[0x61, 0x10]), (0x100, 0x12, 0x100)); // JNO
    assert_eq!(run(&[0x60, 0x10]), (0x100, 0x02, 0x100)); // JO
    assert_eq!(run(&[0xC0, 4, 0]), (0x100, 0x1234, 0x106)); // RET 4
    assert_eq!(run(&[0xC1]), (0x100, 0x1234, 0x102)); // RET
    assert_eq!(run(&[0xC8, 4, 0]), (0x567, 0x1234, 0x108)); // RETF 4
    assert_eq!(run(&[0xC9]), (0x567, 0x1234, 0x104)); // RETF
    assert_eq!(run(&[0xFF, 0xF8]), (0x100, 2, 0xFE)); // PUSH AX

    let mut cpu = cpu_with(CpuModel::Intel8086, &[0xD0, 0xF3]); // SETMO BL
    cpu.step();
    assert_eq!(cpu.bx, 0xFF);
}

#[test]
fn undefined_push_is_an_exception_later() {
    let mut cpu = cpu_with(CpuModel::Intel80286, &[0xFF, 0xF8]);
    cpu.step();
    assert_eq!(vector(&cpu), Some(6));
}

#[test]
fn lock_only_goes_with_changes_to_memory() {
    let error = |program: &[u8]| {
        let mut cpu = cpu_with(CpuModel::Intel80486, program);
        cpu.step();
        vector(&cpu) == Some(6)
    };
    assert!(!error(&[0xF0, 0x00, 0x07])); // ADD [BX],AL
    assert!(!error(&[0xF0, 0x87, 0x07])); // XCHG [BX],AX
    assert!(!error(&[0xF0, 0x26, 0xFF, 0x07])); // INC ES:[BX]
    assert!(!error(&[0xF0, 0x0F, 0xBA, 0x2F, 1])); // BTS [BX],1
    assert!(!error(&[0xF0, 0x0F, 0xC1, 0x07])); // XADD [BX],AX
    assert!(error(&[0xF0, 0x00, 0xC0])); // ADD AL,AL
    assert!(error(&[0xF0, 0x02, 0x07])); // ADD AL,[BX]
    assert!(error(&[0xF0, 0x38, 0x07])); // CMP [BX],AL
    assert!(error(&[0xF0, 0x80, 0x3F, 1])); // CMP [BX],1
    assert!(error(&[0xF0, 0x89, 0x07])); // MOV [BX],AX
    assert!(error(&[0xF0, 0x90])); // NOP

    let mut cpu = cpu_with(CpuModel::Intel80286, &[0xF0, 0x90]);
    cpu.step();
    assert_eq!(cpu.ip, 2);
}

#[test]
fn trap_flag_steps_through_a_program() {
    for model in [CpuModel::Intel8088, CpuModel::Intel80386] {
        // INC AX, INC AX
        let mut cpu = cpu_with(model, &[0x40, 0x40]);
        cpu.flags |= FLAG_TF;
        cpu.step();
        assert_eq!((vector(&cpu), cpu.ax as u16), (Some(1), 1));
        assert_eq!(stack(&cpu, 0), 1);
        // The handler runs with the flag clear, and its IRET sets it again
        assert_eq!(cpu.flags & FLAG_TF, 0);
        cpu.memory.write(0x3001, 0xCF);
        cpu.step();
        assert_eq!((cpu.cs, cpu.ip), (0x100, 1));
        assert_ne!(cpu.flags & FLAG_TF, 0);
        cpu.step();
        assert_eq!((vector(&cpu), cpu.ax as u16), (Some(1), 2));
    }
}

#[test]
fn trap_flag_stops_after_each_round_of_a_repeated_string_instruction() {
    // REP CS: MOVSB, INC AX
    let mut cpu = cpu_with(CpuModel::Intel80386, &[0xF3, 0x2E, 0xA4, 0x40]);
    cpu.memory.write(0x3001, 0xCF); // The handler: IRET
    cpu.cx = 3;
    cpu.flags |= FLAG_TF;
    for (left, next) in [(2, 0), (1, 0), (0, 3)] {
        cpu.step();
        assert_eq!(vector(&cpu), Some(1));
        assert_eq!((cpu.cx, stack(&cpu, 0)), (left, next));
        cpu.step();
        assert_eq!((cpu.cs, cpu.ip), (0x100, next as u32));
    }
}

#[test]
fn trap_flag_leaves_out_interrupts_and_loads_of_ss() {
    let mut cpu = cpu_with(CpuModel::Intel80386, &[0xCD, 0x10]); // INT 10h
    cpu.flags |= FLAG_TF;
    cpu.step();
    assert_eq!(vector(&cpu), Some(0x10));

    // MOV SS,AX; MOV SP,BX
    let mut cpu = cpu_with(CpuModel::Intel80386, &[0x8E, 0xD0, 0x89, 0xDC]);
    (cpu.ax, cpu.bx) = (0x280, 0x80);
    cpu.flags |= FLAG_TF;
    cpu.step();
    assert_eq!((cpu.ip, vector(&cpu)), (2, None));
    cpu.step();
    assert_eq!(vector(&cpu), Some(1));
}

#[test]
fn general_detect_guards_the_debug_registers() {
    // MOV DR7,EAX / MOV EBX,DR6
    let program = [0x0F, 0x23, 0xF8, 0x0F, 0x21, 0xF3];
    let mut cpu = cpu_with(CpuModel::Intel80386, &program);
    cpu.memory.write(0x3001, 0xCF); // The handler: IRET
    cpu.ax = 1 << 13;
    cpu.step();
    assert_eq!((cpu.ip, vector(&cpu)), (3, None));
    cpu.step();
    assert_eq!((vector(&cpu), stack(&cpu, 0)), (Some(1), 3));
    cpu.step();
    cpu.step(); // Works after the handler
    assert_eq!((cpu.ip, cpu.bx), (6, 1 << 13));

    let mut cpu = cpu_with(CpuModel::IntelPentium, &program);
    cpu.step();
    cpu.step();
    assert_eq!(cpu.bx, 0xFFFF_0FF0);
}

#[test]
fn breakpoint_on_execution_comes_before_the_instruction() {
    let mut cpu = cpu_with(CpuModel::Intel80386, &[0x40, 0x43]); // INC AX, INC BX
    cpu.debug_regs[2] = 0x1001;
    cpu.debug_regs[7] = 1 << 4;
    cpu.step();
    assert_eq!((cpu.ip, vector(&cpu)), (1, None));
    cpu.step();
    assert_eq!((vector(&cpu), cpu.bx), (Some(1), 0));
    assert_eq!(cpu.debug_regs[6] & 0xF, 1 << 2);
    assert_eq!(stack(&cpu, 0), 1);

    // With the resume flag the instruction runs, once
    (cpu.cs, cpu.ip) = (0x100, 1);
    cpu.flags |= 1 << 16;
    cpu.step();
    assert_eq!((cpu.ip, cpu.bx, cpu.flags >> 16), (2, 1, 0));
}

#[test]
fn breakpoints_on_data_come_after_the_access() {
    // MOV AX,[BX]; MOV [BX],AX
    let program = [0x8B, 0x07, 0x89, 0x07];
    // Address, length and kind of the breakpoint: which instruction stops?
    for (address, length, kind, stops_at) in [
        (0x500, 0b11, 0b01, Some(4)), // Writes
        (0x500, 0b11, 0b11, Some(2)), // Reads and writes
        (0x501, 0b00, 0b11, Some(2)), // The second byte only
        (0x502, 0b00, 0b11, None),
    ] {
        let mut cpu = cpu_with(CpuModel::Intel80386, &program);
        cpu.bx = 0x500;
        cpu.debug_regs[0] = address;
        cpu.debug_regs[7] = 1 | kind << 16 | length << 18;
        cpu.step();
        if vector(&cpu).is_none() {
            cpu.step();
        }
        let stopped = vector(&cpu).map(|_| stack(&cpu, 0));
        assert_eq!(stopped, stops_at, "{address:X} {length:b} {kind:b}");
    }
}

#[test]
fn icebp_is_a_debug_exception() {
    let mut cpu = cpu_with(CpuModel::Intel80386, &[0xF1]);
    cpu.step();
    assert_eq!((vector(&cpu), stack(&cpu, 0)), (Some(1), 1));
}

#[test]
fn opcodes_of_later_models_are_undefined() {
    // MOVSX, MOVZX, BSF, BSR, BT, BTS, BTR, BTC, SHLD, SHRD, SETO, PUSH FS, LSS
    for second in [
        0xBE, 0xB6, 0xBC, 0xBD, 0xA3, 0xAB, 0xB3, 0xBB, 0xA4, 0xAC, 0x90, 0xA0, 0xB2,
    ] {
        let program = [0x0F, second, 0x07, 0x01];
        for (model, expected) in [
            (CpuModel::Intel80186, Some(6)),
            (CpuModel::Intel80286, Some(6)),
            (CpuModel::Intel80386, None),
        ] {
            let mut cpu = cpu_with(model, &program);
            cpu.step();
            assert_eq!(vector(&cpu), expected, "{model:?} 0F {second:02X}");
        }
        // POP CS
        let mut cpu = cpu_with(CpuModel::Intel8086, &program);
        cpu.memory.write_u16(0x2100, 0x1234);
        cpu.step();
        assert_eq!((cpu.cs, cpu.ip, cpu.sp), (0x1234, 1, 0x102));
    }
    for (prefix, model) in [
        (0x64, CpuModel::Intel80286),
        (0x65, CpuModel::Intel80286),
        (0x66, CpuModel::Intel80286),
        (0x67, CpuModel::Intel80286),
    ] {
        let mut cpu = cpu_with(model, &[prefix, 0x90]);
        cpu.step();
        assert_eq!(vector(&cpu), Some(6), "{prefix:02X}");
    }
}

#[test]
fn operands_have_to_be_inside_the_segment_from_the_80286() {
    // A word at offset FFFFh with MOV AX,[BX], MOV [BX],AX, PUSH AX, and
    // MOVSW from there
    for (program, expected) in [
        (&[0x8Bu8, 0x07][..], 13),
        (&[0x89, 0x07], 13),
        (&[0x50], 12),
        (&[0xF3, 0xA5], 13),
    ] {
        for model in [
            CpuModel::Intel80286,
            CpuModel::Intel80386,
            CpuModel::IntelPentium,
        ] {
            let mut cpu = cpu_with(model, program);
            (cpu.ds, cpu.es) = (0x400, 0x400);
            (cpu.ax, cpu.bx, cpu.cx) = (0x1234, 0xFFFF, 2);
            (cpu.si, cpu.di) = (0xFFFD, 0x10);
            if expected == 12 {
                // Pushed to FFFFh, but the frame of the exception fits
                cpu.sp = 1;
                cpu.step();
                assert!(cpu.is_shutdown(), "{model:?}");
                continue;
            }
            cpu.step();
            assert_eq!(vector(&cpu), Some(expected), "{model:?} {program:02X?}");
            assert_eq!(stack(&cpu, 0), 0, "restarts at the instruction");
            assert_eq!(cpu.ax, 0x1234);
            if program[0] == 0xF3 {
                // The first word was copied
                assert_eq!((cpu.cx, cpu.si, cpu.di), (1, 0xFFFF, 0x12));
            }
        }
        // Wraps to offset 0
        let mut cpu = cpu_with(CpuModel::Intel8086, program);
        cpu.sp = 0x101;
        cpu.step();
        assert_eq!(vector(&cpu), None);
    }
}

/// A CPU in protected mode with one data segment, in DS, of the access rights
/// `rights` and the limit 0FFFh at the linear address 20000h
fn cpu_with_segment(rights: u8, program: &[u8]) -> Cpu8086<ArrayMemory> {
    let mut cpu = cpu_with(CpuModel::Intel80386, program);
    let stack = pmode::SegmentCache::real_mode(cpu.ss, false);
    let code = pmode::SegmentCache::real_mode(cpu.cs, true);
    cpu.protected_mode_mut().msw |= 1;
    cpu.on_cr0_written(false);
    cpu.seg_cache[SEG_SS] = stack;
    cpu.seg_cache[SEG_CS] = code;
    cpu.ds = 8;
    cpu.seg_cache[SEG_DS] = pmode::SegmentCache {
        selector: 8,
        base: 0x2_0000,
        limit: 0xFFF,
        access: rights,
        flags: 0,
        valid: true,
        real_mode: false,
    };
    cpu
}

#[test]
fn limits_and_rights_of_descriptors_are_checked() {
    let (read, write) = ([0x8B, 0x07], [0x89, 0x07]);
    // Data, read-only data, data that grows down, code, unreadable code
    for (rights, offset, can_read, can_write) in [
        (0x93, 0x0FFE, true, true),
        (0x93, 0x0FFF, false, false),
        (0x91, 0x0FFE, true, false),
        (0x97, 0x0FFF, false, false),
        (0x97, 0x1000, true, true),
        (0x97, 0xFFFE, true, true),
        (0x97, 0xFFFF, false, false),
        (0x9B, 0x0000, true, false),
        (0x99, 0x0000, false, false),
    ] {
        for (program, is_allowed) in [(&read, can_read), (&write, can_write)] {
            let mut cpu = cpu_with_segment(rights, program);
            (cpu.ax, cpu.bx) = (0x55AA, offset);
            cpu.memory.write_u16(0x2_0000 + offset, 0x1234);
            let ip = cpu.ip;
            cpu.step();
            // There is no interrupt table: a fault ends in a shutdown
            assert_eq!(
                cpu.is_shutdown(),
                !is_allowed,
                "{rights:02X} {offset:04X} {program:02X?}"
            );
            let stored = cpu.memory.read_u16(0x2_0000 + offset);
            let expected = if !is_allowed {
                (0x55AA, 0x1234)
            } else if program == &read {
                (0x1234, 0x1234)
            } else {
                (0x55AA, 0x55AA)
            };
            assert_eq!((cpu.ax as u16, stored), expected);
            assert_eq!(cpu.ip != ip, is_allowed);
        }
    }
}

/// "Unreal mode": the limit of a load in protected mode stays in real mode
#[test]
fn real_mode_keeps_the_limit_of_protected_mode() {
    let mut cpu = cpu_with(CpuModel::Intel80386, &[0x67, 0x8A, 0x03]); // MOV AL,[EBX]
    cpu.seg_cache[SEG_DS].limit = u32::MAX;
    cpu.bx = 0x2_0000;
    cpu.memory.load_program(0x2_0000, &[0x77]);
    cpu.step();
    assert_eq!(cpu.ax & 0xFF, 0x77);
}

/// Windows 95 divides to tell an Intel processor from a Cyrix and a NexGen,
/// which do not change the flags
#[test]
fn division_changes_the_flags_from_the_80386() {
    let cyrix = [
        0x90, 0x33, 0xC0, 0x9E, // XOR AX, AX; SAHF
        0xB8, 5, 0, 0xBB, 2, 0, // MOV AX, 5; MOV BX, 2
        0xF6, 0xF3, 0x9F, 0xF4, // DIV BL; LAHF; HLT
    ];
    let nexgen = [
        0x90, 0xB8, 0x55, 0x55, 0x33, 0xD2, // MOV AX, 5555h; XOR DX, DX
        0xB9, 2, 0, 0xF7, 0xF1, 0x9F, 0xF4, // MOV CX, 2; DIV CX; LAHF; HLT
    ];
    for model in CpuModel::ALL {
        let is_later = model.supports_80386_instructions();
        let ah = |program: &[u8], fast: bool| {
            let mut cpu = cpu_with(model, program);
            while !cpu.is_halted() {
                if !fast || cpu.run(1000) == 0 {
                    cpu.step();
                }
            }
            cpu.ax >> 8 & 0xFF
        };
        for fast in [false, true] {
            assert_eq!(ah(&cyrix, fast) != 2, is_later, "{model:?}");
            assert_eq!(ah(&nexgen, fast) & 0x40 == 0, is_later, "{model:?}");
        }
    }
}

/// Results of a real 386EX, from SingleStepTests
#[test]
fn flags_after_division_are_those_of_a_386() {
    // Width, signed, dividend, divisor, CF PF AF ZF SF OF afterwards
    for (w, signed, dividend, divisor, flags) in [
        (1, false, 0xE6DF, 0xFF, 0x095),
        (1, false, 0x3CE2, 0x86, 0x881),
        (1, false, 0x0396, 0x0B, 0x014),
        (2, false, 0x6DED_8000, 0x8000, 0x044),
        (2, false, 0x6BB1_7FFF, 0xD9F0, 0x885),
        (4, false, 0x7254_D9C5_0000_0016, 0x92BB_061B, 0x881),
        (4, false, 0x1DF2_64FA_8DDE_316E, 0xB6FE_4E5B, 0x000),
        (1, true, 0x316E, 0x64, 0x085),
        (1, true, 0x0000, 0xFF, 0x084),
        (1, true, 0xFFFF, 0x44, 0x011),
        // No remainder from a negative dividend
        (1, true, 0xFFFF, 0x01, 0x055),
        (1, true, 0xF220, 0x20, 0x045),
        (1, true, 0xFEA2, 0xCE, 0x044),
        (2, true, 0xF05B_4F8C, 0x4F8C, 0x011),
        (2, true, 0xEA98_0000, 0x8000, 0x044),
        (4, true, 0x1C40_2139, 0x0000_0001, 0x095),
        (4, true, 0xFFFF_FFFF_E30D_4692, 0xFFFF_FFFF, 0x044),
    ] as [(u32, bool, u64, u32, u32); 17]
    {
        let mod_rm = if signed { 0xFB } else { 0xF3 }; // by (E)BX
        let program: &[u8] = match w {
            1 => &[0x90, 0xF6, mod_rm, 0xF4],
            2 => &[0x90, 0xF7, mod_rm, 0xF4],
            _ => &[0x90, 0x66, 0xF7, mod_rm, 0xF4],
        };
        for fast in [false, true] {
            for before in [0x002, 0x8D7] {
                let mut cpu = cpu_with(CpuModel::Intel80486DX2, program);
                cpu.flags = before;
                cpu.bx = divisor;
                (cpu.ax, cpu.dx) = match w {
                    1 => (dividend as u32, 0),
                    2 => (dividend as u32 & 0xFFFF, (dividend >> 16) as u32),
                    _ => (dividend as u32, (dividend >> 32) as u32),
                };
                while !cpu.is_halted() {
                    if !fast || cpu.run(1000) == 0 {
                        cpu.step();
                    }
                }
                assert_eq!(cpu.cs, 0x100);
                assert_eq!(
                    cpu.flags & 0x8D5,
                    flags,
                    "{dividend:X} / {divisor:X}, width {w}, signed {signed}, fast {fast}"
                );
            }
        }
    }
}
