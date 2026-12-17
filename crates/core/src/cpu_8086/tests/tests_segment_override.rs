//! Regression tests for segment override prefix scoping and HLT wake-up (issue #169)
//!
//! FreeCOM (Watcom C) emits `ES: TEST AX,AX`, a register-only instruction with a
//! redundant segment prefix. The prefix was never consumed, so it leaked into the
//! next memory access and redirected it to ES. In FreeDOS this made `TYPE` loop
//! forever: `INC word [BP-8]` (the loop counter) was written to ES instead of SS.

use crate::cpu_8086::ArrayMemory;
use crate::cpu_8086::{Cpu8086, CpuModel, Memory8086, FLAG_IF};

fn cpu_with_program(program: &[u8]) -> Cpu8086<ArrayMemory> {
    let mut cpu = Cpu8086::with_model(ArrayMemory::new(), CpuModel::Intel80186);
    cpu.cs = 0x1000;
    cpu.ip = 0x0000;
    cpu.memory.load_program(0x10000, program);
    cpu
}

#[test]
fn test_unused_segment_override_does_not_leak_to_next_instruction() {
    let mut cpu = cpu_with_program(&[
        0x26, 0x85, 0xC0, // ES: TEST AX,AX (override not used)
        0xFF, 0x46, 0xF8, // INC word [BP-8] (must use SS)
    ]);
    cpu.ss = 0x2000;
    cpu.es = 0x3000;
    cpu.ds = 0x4000;
    cpu.bp = 0x0100;

    cpu.step(); // ES: TEST AX,AX
    cpu.step(); // INC word [BP-8]

    assert_eq!(cpu.memory.read(0x200F8), 1, "INC must hit SS:BP-8");
    assert_eq!(cpu.memory.read(0x300F8), 0, "INC must not hit ES:BP-8");
}

#[test]
fn test_unused_segment_override_does_not_leak_to_mov_load() {
    let mut cpu = cpu_with_program(&[
        0x2E, 0x89, 0xEC, // CS: MOV SP,BP (override not used)
        0x8B, 0x07, // MOV AX,[BX] (must use DS)
    ]);
    cpu.ds = 0x4000;
    cpu.bx = 0x0010;
    cpu.memory.write(0x40010, 0x34);
    cpu.memory.write(0x40011, 0x12);

    cpu.step();
    cpu.step();

    assert_eq!(cpu.ax & 0xFFFF, 0x1234);
}

#[test]
fn test_segment_override_still_applies_to_its_instruction() {
    let mut cpu = cpu_with_program(&[
        0x26, 0x8B, 0x07, // MOV AX,ES:[BX]
    ]);
    cpu.ds = 0x4000;
    cpu.es = 0x5000;
    cpu.bx = 0x0010;
    cpu.memory.write(0x50010, 0xCD);
    cpu.memory.write(0x50011, 0xAB);

    cpu.step();

    assert_eq!(cpu.ax & 0xFFFF, 0xABCD);
}

#[test]
fn test_hlt_wakes_on_hardware_interrupt() {
    let mut cpu = cpu_with_program(&[0xF4]); // HLT
    cpu.flags |= FLAG_IF;
    cpu.ss = 0x2000;
    cpu.sp = 0x0100;
    // INT 08h vector -> 0000:0500
    cpu.memory.write(0x20, 0x00);
    cpu.memory.write(0x21, 0x05);

    cpu.step();
    assert!(cpu.is_halted());
    assert!(cpu.is_halted_by_hlt());

    assert!(cpu.trigger_hardware_interrupt(0x08));
    assert!(!cpu.is_halted());
    assert_eq!(cpu.cs, 0x0000);
    assert_eq!(cpu.ip, 0x0500);
}

#[test]
fn test_set_halted_is_not_hlt() {
    let mut cpu = cpu_with_program(&[0x90]);
    cpu.set_halted(true); // e.g. blocking BIOS keyboard read
    assert!(cpu.is_halted());
    assert!(!cpu.is_halted_by_hlt());
}
