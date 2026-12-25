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
