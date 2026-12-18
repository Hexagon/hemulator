//! Tests for 80386 operand/address-size forms and two-byte instructions
//! implemented in `op386.rs`

use crate::cpu_8086::ArrayMemory;
use crate::cpu_8086::{Cpu8086, CpuModel, Memory8086, FLAG_CF, FLAG_ZF};

/// 386 CPU with `code` at 1000:0000, DS=ES=SS=0
fn cpu_with(code: &[u8]) -> Cpu8086<ArrayMemory> {
    let mut cpu = Cpu8086::with_model(ArrayMemory::new(), CpuModel::Intel80386);
    cpu.memory.load_program(0x10000, code);
    cpu.cs = 0x1000;
    cpu.ip = 0;
    cpu.ds = 0;
    cpu.es = 0;
    cpu.ss = 0;
    cpu.sp = 0x8000;
    cpu
}

#[test]
fn mov_r32_imm32_and_alu_eax_imm32() {
    // MOV EBX, 12345678h; MOV EAX, 0F0000001h; ADD EAX, 10000000h; CMP EAX, 1
    let mut cpu = cpu_with(&[
        0x66, 0xBB, 0x78, 0x56, 0x34, 0x12, 0x66, 0xB8, 0x01, 0x00, 0x00, 0xF0, 0x66, 0x05, 0x00,
        0x00, 0x00, 0x10, 0x66, 0x3D, 0x01, 0x00, 0x00, 0x00,
    ]);
    for _ in 0..3 {
        cpu.step();
    }
    assert_eq!(cpu.bx, 0x1234_5678);
    assert_eq!(cpu.ax, 0x0000_0001);
    assert!(cpu.get_flag(FLAG_CF), "carry out of bit 31");
    cpu.step();
    assert!(cpu.get_flag(FLAG_ZF), "CMP EAX,1 equal");
    assert_eq!(cpu.ip, 24);
}

#[test]
fn jcc_near_rel16() {
    // XOR AX,AX (ZF=1); JZ +0x0100 (0F 84 00 01)
    let mut cpu = cpu_with(&[0x31, 0xC0, 0x0F, 0x84, 0x00, 0x01]);
    cpu.step();
    cpu.step();
    assert_eq!(cpu.ip, 0x0106);
    // JNZ not taken
    let mut cpu = cpu_with(&[0x31, 0xC0, 0x0F, 0x85, 0x00, 0x01]);
    cpu.step();
    cpu.step();
    assert_eq!(cpu.ip, 6);
}

#[test]
fn bt_family_register_and_memory() {
    // BTS word [0x200], AX with AX=17 -> sets bit 1 of the word at 0x202
    let mut cpu = cpu_with(&[0x0F, 0xAB, 0x06, 0x00, 0x02]);
    cpu.ax = 17;
    cpu.step();
    assert_eq!(cpu.memory.read(0x202), 0x02);
    assert!(!cpu.get_flag(FLAG_CF));
    // BT EDX, 31 (0F BA /4) with bit set
    let mut cpu = cpu_with(&[0x66, 0x0F, 0xBA, 0xE2, 31]);
    cpu.dx = 0x8000_0000;
    cpu.step();
    assert!(cpu.get_flag(FLAG_CF));
    // BTR word [0x300], 3
    let mut cpu = cpu_with(&[0x0F, 0xBA, 0x36, 0x00, 0x03, 3]);
    cpu.memory.write(0x300, 0xFF);
    cpu.step();
    assert_eq!(cpu.memory.read(0x300), 0xF7);
    assert!(cpu.get_flag(FLAG_CF));
    assert_eq!(cpu.ip, 6);
}

#[test]
fn imul_movzx_movsx_bsf_bsr() {
    // IMUL EAX, ECX
    let mut cpu = cpu_with(&[0x66, 0x0F, 0xAF, 0xC1]);
    cpu.ax = 0x10000;
    cpu.cx = 0x30;
    cpu.step();
    assert_eq!(cpu.ax, 0x30_0000);
    // MOVSX EBX, AL ; MOVZX ECX, AX
    let mut cpu = cpu_with(&[0x66, 0x0F, 0xBE, 0xD8, 0x66, 0x0F, 0xB7, 0xC8]);
    cpu.ax = 0xFFFF_9080;
    cpu.step();
    cpu.step();
    assert_eq!(cpu.bx, 0xFFFF_FF80);
    assert_eq!(cpu.cx, 0x0000_9080);
    // BSF EAX, EDX ; BSR ECX, EDX
    let mut cpu = cpu_with(&[0x66, 0x0F, 0xBC, 0xC2, 0x66, 0x0F, 0xBD, 0xCA]);
    cpu.dx = 0x0010_0100;
    cpu.step();
    cpu.step();
    assert_eq!(cpu.ax, 8);
    assert_eq!(cpu.cx, 20);
}

#[test]
fn shld_shrd_32() {
    // SHLD EAX, EDX, 8 ; SHRD EBX, ECX, CL (CL=4)
    let mut cpu = cpu_with(&[0x66, 0x0F, 0xA4, 0xD0, 8, 0x66, 0x0F, 0xAD, 0xCB]);
    cpu.ax = 0x1122_3344;
    cpu.dx = 0xAABB_CCDD;
    cpu.bx = 0x1234_5678;
    cpu.cx = 0x0000_0004;
    cpu.step();
    assert_eq!(cpu.ax, 0x2233_44AA);
    cpu.step();
    assert_eq!(cpu.bx, 0x4123_4567);
}

#[test]
fn mul_div_32_and_cdq() {
    // MOV EAX,-7 ; CDQ ; MOV ECX,2 ; IDIV ECX
    let mut cpu = cpu_with(&[
        0x66, 0xB8, 0xF9, 0xFF, 0xFF, 0xFF, 0x66, 0x99, 0x66, 0xB9, 0x02, 0x00, 0x00, 0x00, 0x66,
        0xF7, 0xF9,
    ]);
    for _ in 0..4 {
        cpu.step();
    }
    assert_eq!(cpu.ax, (-3i32) as u32);
    assert_eq!(cpu.dx, (-1i32) as u32);
    // MUL ECX: 0x80000000 * 4
    let mut cpu = cpu_with(&[0x66, 0xF7, 0xE1]);
    cpu.ax = 0x8000_0000;
    cpu.cx = 4;
    cpu.step();
    assert_eq!((cpu.dx, cpu.ax), (2, 0));
    assert!(cpu.get_flag(FLAG_CF));
}

#[test]
fn address_size_prefix_on_16bit_operands() {
    // 67 8B 04 58: MOV AX, [EAX+EBX*2]
    let mut cpu = cpu_with(&[0x67, 0x8B, 0x04, 0x58]);
    cpu.ax = 0x100;
    cpu.bx = 0x80;
    cpu.memory.write(0x200, 0x34);
    cpu.memory.write(0x201, 0x12);
    cpu.step();
    assert_eq!(cpu.ax & 0xFFFF, 0x1234);
    assert_eq!(cpu.ip, 4);
    // 66 67 8D 44 8B 08: LEA EAX, [EBX+ECX*4+8]
    let mut cpu = cpu_with(&[0x66, 0x67, 0x8D, 0x44, 0x8B, 0x08]);
    cpu.bx = 0x0001_0000;
    cpu.cx = 0x10;
    cpu.step();
    assert_eq!(cpu.ax, 0x0001_0048);
    assert_eq!(cpu.ip, 6);
}

#[test]
fn loop_with_ecx_and_moffs32() {
    // 67 E2 FE: LOOP $ using ECX
    let mut cpu = cpu_with(&[0x67, 0xE2, 0xFD]);
    cpu.cx = 0x0001_0001;
    cpu.step();
    assert_eq!(cpu.cx, 0x0001_0000);
    assert_eq!(cpu.ip, 0);
    // 66 A1 00 03: MOV EAX, [0300]
    let mut cpu = cpu_with(&[0x66, 0xA1, 0x00, 0x03]);
    for (i, b) in [0x78u8, 0x56, 0x34, 0x12].iter().enumerate() {
        cpu.memory.write(0x300 + i as u32, *b);
    }
    cpu.step();
    assert_eq!(cpu.ax, 0x1234_5678);
    assert_eq!(cpu.ip, 4);
}

#[test]
fn push_pop_32_keep_16bit_stack_pointer() {
    // PUSH EAX with SP=0 wraps to FFFC; POP EBX
    let mut cpu = cpu_with(&[0x66, 0x50, 0x66, 0x5B]);
    cpu.sp = 0;
    cpu.ax = 0xDEAD_BEEF;
    cpu.step();
    assert_eq!(cpu.sp, 0xFFFC);
    cpu.step();
    assert_eq!(cpu.sp, 0);
    assert_eq!(cpu.bx, 0xDEAD_BEEF);
}

#[test]
fn debug_registers() {
    // MOV DR7, EAX ; MOV EBX, DR7 ; MOV ECX, DR5 (alias of DR7)
    let mut cpu = cpu_with(&[0x0F, 0x23, 0xF8, 0x0F, 0x21, 0xFB, 0x0F, 0x21, 0xE9]);
    cpu.ax = 0x0000_0400;
    cpu.step();
    cpu.step();
    cpu.step();
    assert_eq!(cpu.bx, 0x400);
    assert_eq!(cpu.cx, 0x400);
}

#[test]
fn undefined_0f_opcode_raises_ud() {
    // 0F FF is undefined: INT 6 through the real-mode IVT
    let mut cpu = cpu_with(&[0x0F, 0xFF]);
    cpu.memory.write(6 * 4, 0x34);
    cpu.memory.write(6 * 4 + 1, 0x12);
    cpu.memory.write(6 * 4 + 2, 0x00);
    cpu.memory.write(6 * 4 + 3, 0x20);
    cpu.step();
    assert_eq!((cpu.cs, cpu.ip), (0x2000, 0x1234));
    // Return address points at the faulting instruction
    assert_eq!(cpu.memory.read(0x7FFA), 0x00);
}

#[test]
fn group5_with_32bit_operands() {
    // PUSH dword [0x300]; INC dword [0x300]; CALL EAX
    let mut cpu = cpu_with(&[
        0x66, 0xFF, 0x36, 0x00, 0x03, 0x66, 0xFF, 0x06, 0x00, 0x03, 0x66, 0xFF, 0xD0,
    ]);
    for (i, b) in [0xFFu8, 0xFF, 0x00, 0x10].iter().enumerate() {
        cpu.memory.write(0x300 + i as u32, *b);
    }
    cpu.ax = 0x40;
    cpu.step();
    assert_eq!(cpu.sp, 0x7FFC);
    assert_eq!(cpu.read_u32(0, 0x7FFCu32), 0x1000_FFFF);
    cpu.step();
    assert_eq!(cpu.read_u32(0, 0x300u32), 0x1001_0000);
    cpu.step();
    assert_eq!(cpu.ip, 0x40);
    assert_eq!(cpu.sp, 0x7FF8);
    assert_eq!(cpu.read_u32(0, 0x7FF8u32), 13);
}

#[test]
fn mov_rm_fs_gs() {
    // MOV [0400], FS ; MOV AX, GS ; MOV EBX, FS (zero-extended)
    let mut cpu = cpu_with(&[0x8C, 0x26, 0x00, 0x04, 0x8C, 0xE8, 0x66, 0x8C, 0xE3]);
    cpu.fs = 0x1234;
    cpu.gs = 0x5678;
    cpu.es = 0x9ABC;
    cpu.bx = 0xFFFF_FFFF;
    cpu.step();
    cpu.step();
    cpu.step();
    assert_eq!(cpu.memory.read(0x400), 0x34);
    assert_eq!(cpu.memory.read(0x401), 0x12);
    assert_eq!(cpu.ax & 0xFFFF, 0x5678);
    assert_eq!(cpu.bx, 0x1234);
}
