//! Protected mode tests (80286/80386): descriptor loading, IDT delivery,
//! faults, privilege changes through the TSS, call gates and system
//! instructions.

use crate::cpu_8086::{Cpu8086, CpuModel, Memory8086};

/// 2MB flat memory with an I/O log
struct Mem {
    data: Vec<u8>,
    io_writes: Vec<(u16, u8)>,
}

impl Mem {
    fn new() -> Self {
        Self {
            data: vec![0; 0x20_0000],
            io_writes: Vec::new(),
        }
    }
    fn load(&mut self, addr: u32, bytes: &[u8]) {
        self.data[addr as usize..addr as usize + bytes.len()].copy_from_slice(bytes);
    }
    fn r16(&self, addr: u32) -> u16 {
        self.data[addr as usize] as u16 | (self.data[addr as usize + 1] as u16) << 8
    }
}

impl Memory8086 for Mem {
    fn read(&self, addr: u32) -> u8 {
        self.data[(addr as usize) % self.data.len()]
    }
    fn write(&mut self, addr: u32, val: u8) {
        let len = self.data.len();
        self.data[(addr as usize) % len] = val;
    }
    fn io_read(&mut self, port: u16) -> u8 {
        port as u8
    }
    fn io_write(&mut self, port: u16, val: u8) {
        self.io_writes.push((port, val));
    }
}

fn desc(base: u32, limit: u32, access: u8, flags: u8) -> [u8; 8] {
    [
        limit as u8,
        (limit >> 8) as u8,
        base as u8,
        (base >> 8) as u8,
        (base >> 16) as u8,
        access,
        ((limit >> 16) & 0x0F) as u8 | (flags << 4),
        (base >> 24) as u8,
    ]
}

fn gate(sel: u16, offset: u32, access: u8, params: u8) -> [u8; 8] {
    [
        offset as u8,
        (offset >> 8) as u8,
        sel as u8,
        (sel >> 8) as u8,
        params,
        access,
        (offset >> 16) as u8,
        (offset >> 24) as u8,
    ]
}

const GDT: u32 = 0x1000;
const IDT: u32 = 0x2000;
const TSS: u32 = 0x7000;
const CODE0: u32 = 0x20000;
const DATA0: u32 = 0x30000;
const STACK0: u32 = 0x40000;
const CODE3: u32 = 0x50000;
const DATA3: u32 = 0x60000;
const HANDLERS: u32 = 0x70000;

const SEL_CODE0: u16 = 0x08;
const SEL_STACK0: u16 = 0x18;
const SEL_CODE3: u16 = 0x23;
const SEL_DATA3: u16 = 0x2B;
const SEL_GATE3: u16 = 0x3B;
const SEL_NOTPRESENT: u16 = 0x40;
const SEL_HANDLERS: u16 = 0x48;
const SEL_CODE_NP: u16 = 0x58;

fn set_idt(cpu: &mut Cpu8086<Mem>, vector: u8, offset: u16, access: u8) {
    cpu.memory.load(
        IDT + vector as u32 * 8,
        &gate(SEL_HANDLERS, offset as u32, access, 0),
    );
}

/// Build the tables and run a real-mode stub that enters protected mode and
/// jumps to CODE0:0000.
fn boot_pm(model: CpuModel) -> Cpu8086<Mem> {
    let mut cpu = Cpu8086::with_model(Mem::new(), model);
    let entries: Vec<[u8; 8]> = vec![
        [0; 8],
        desc(CODE0, 0xFFFF, 0x9A, 0),
        desc(DATA0, 0xFFFF, 0x92, 0),
        desc(STACK0, 0xFFFF, 0x92, 0),
        desc(CODE3, 0xFFFF, 0xFA, 0),
        desc(DATA3, 0xFFFF, 0xF2, 0),
        desc(TSS, 0x2B, 0x81, 0),
        gate(SEL_CODE0, 0x0100, 0xE4, 1),
        desc(0x80000, 0xFFFF, 0x12, 0),
        desc(HANDLERS, 0xFFFF, 0x9A, 0),
        desc(0x100000, 0xFFFF, 0x92, 0),
        desc(0x90000, 0xFFFF, 0x1A, 0),
    ];
    for (i, e) in entries.iter().enumerate() {
        cpu.memory.load(GDT + i as u32 * 8, e);
    }
    // GDTR / IDTR pseudo descriptors
    let gdt_limit = (entries.len() * 8 - 1) as u16;
    cpu.memory.load(
        0x600,
        &[
            gdt_limit as u8,
            (gdt_limit >> 8) as u8,
            0x00,
            0x10,
            0x00,
            0x00,
        ],
    );
    cpu.memory
        .load(0x608, &[0xFF, 0x07, 0x00, 0x20, 0x00, 0x00]);
    // 286 TSS: SP0 = 0x0F00, SS0 = SEL_STACK0
    cpu.memory
        .load(TSS + 2, &[0x00, 0x0F, SEL_STACK0 as u8, 0x00]);
    // Default handlers: every vector -> HANDLERS:0xFF00 (HLT)
    for v in 0..=255u8 {
        set_idt(&mut cpu, v, 0xFF00, 0x86);
    }
    cpu.memory.load(HANDLERS + 0xFF00, &[0xF4]);

    let prog = [
        0x0F, 0x01, 0x16, 0x00, 0x06, // LGDT [0600]
        0x0F, 0x01, 0x1E, 0x08, 0x06, // LIDT [0608]
        0xB8, 0x01, 0x00, // MOV AX,1
        0x0F, 0x01, 0xF0, // LMSW AX
        0xEA, 0x00, 0x00, 0x08, 0x00, // JMP 0008:0000
    ];
    cpu.memory.load(0x7C00, &prog);
    cpu.cs = 0;
    cpu.ip = 0x7C00;
    cpu.reset_segment_caches();
    for _ in 0..5 {
        cpu.step();
    }
    assert!(cpu.in_protected_mode());
    assert_eq!(cpu.cs, SEL_CODE0);
    assert_eq!(cpu.ip, 0);
    cpu
}

/// Code that sets up SS:SP = STACK0:1000 and DS = DATA0
const SETUP0: [u8; 13] = [
    0xB8, 0x18, 0x00, // MOV AX,18
    0x8E, 0xD0, // MOV SS,AX
    0xBC, 0x00, 0x10, // MOV SP,1000
    0xB8, 0x10, 0x00, // MOV AX,10
    0x8E, 0xD8, // MOV DS,AX
];

fn run(cpu: &mut Cpu8086<Mem>, n: usize) {
    for _ in 0..n {
        cpu.step();
    }
}

#[test]
fn enter_protected_mode_and_use_descriptor_bases() {
    let mut cpu = boot_pm(CpuModel::Intel80286);
    let mut code = SETUP0.to_vec();
    code.extend_from_slice(&[0xC6, 0x06, 0x34, 0x12, 0x5A]); // MOV BYTE [1234],5A
    cpu.memory.load(CODE0, &code);
    run(&mut cpu, 6);
    assert_eq!(cpu.memory.data[(DATA0 + 0x1234) as usize], 0x5A);
    assert_eq!(cpu.segment_cache(3).base, DATA0);
    assert_eq!(cpu.cpl(), 0);
}

#[test]
fn data_above_one_megabyte() {
    let mut cpu = boot_pm(CpuModel::Intel80286);
    let mut code = SETUP0.to_vec();
    code.extend_from_slice(&[
        0xB8, 0x50, 0x00, // MOV AX,50
        0x8E, 0xC0, // MOV ES,AX
        0x26, 0xC6, 0x06, 0x10, 0x00, 0x77, // MOV BYTE ES:[0010],77
    ]);
    cpu.memory.load(CODE0, &code);
    run(&mut cpu, 8);
    assert_eq!(cpu.memory.data[0x100010], 0x77);
}

#[test]
fn invalid_selector_raises_gp_with_error_code() {
    let mut cpu = boot_pm(CpuModel::Intel80286);
    let mut code = SETUP0.to_vec();
    code.extend_from_slice(&[0xB8, 0xF8, 0x07, 0x8E, 0xC0]); // MOV AX,7F8 ; MOV ES,AX
    cpu.memory.load(CODE0, &code);
    run(&mut cpu, 7);
    // Handler for #GP is HANDLERS:FF00 with error code on the stack
    assert_eq!(cpu.cs, SEL_HANDLERS);
    assert_eq!(cpu.ip, 0xFF00);
    let sp = STACK0 + cpu.sp;
    assert_eq!(cpu.memory.r16(sp), 0x07F8); // error code
    assert_eq!(cpu.memory.r16(sp + 2), 13 + 3); // IP of MOV ES,AX
    assert_eq!(cpu.memory.r16(sp + 4), SEL_CODE0);
    assert_eq!(cpu.es, 0); // unchanged
}

#[test]
fn not_present_segment_raises_np() {
    let mut cpu = boot_pm(CpuModel::Intel80286);
    let mut code = SETUP0.to_vec();
    code.extend_from_slice(&[0xB8, 0x40, 0x00, 0x8E, 0xC0]); // MOV ES,40 (not present)
    cpu.memory.load(CODE0, &code);
    set_idt(&mut cpu, 11, 0x0200, 0x86);
    cpu.memory.load(HANDLERS + 0x200, &[0xF4]);
    run(&mut cpu, 7);
    assert_eq!(cpu.ip, 0x0200);
    assert_eq!(cpu.memory.r16(STACK0 + cpu.sp), SEL_NOTPRESENT);
}

#[test]
fn not_present_code_is_restartable() {
    // #NP handler marks the segment present and IRETs; the far call is
    // restarted and succeeds (the demand loading scheme Windows uses).
    let mut cpu = boot_pm(CpuModel::Intel80286);
    let mut code = SETUP0.to_vec();
    code.extend_from_slice(&[0x9A, 0x00, 0x00, SEL_CODE_NP as u8, 0x00]); // CALL 58:0000
    cpu.memory.load(CODE0, &code);
    set_idt(&mut cpu, 11, 0x0300, 0x86);
    // Handler: ADD SP,2 ; MOV AX,10 ; MOV ES,AX ;
    //          ES: OR BYTE [GDT+58+5 - DATA0],80 ; IRET
    // Make DATA0 alias the GDT region instead: use a separate selector.
    let gdt_alias_off = (GDT + SEL_CODE_NP as u32 + 5) as u16;
    cpu.memory.load(
        GDT + 0x60,
        &desc(0, 0xFFFF, 0x92, 0), // 0x60: flat data at 0
    );
    // extend GDT limit
    cpu.memory.load(0x600, &[0x67, 0x00]);
    let handler = [
        0x83,
        0xC4,
        0x02, // ADD SP,2 (drop error code)
        0xB8,
        0x60,
        0x00, // MOV AX,60
        0x8E,
        0xC0, // MOV ES,AX
        0x26,
        0x80,
        0x0E,
        gdt_alias_off as u8,
        (gdt_alias_off >> 8) as u8,
        0x80, // OR BYTE ES:[off],80
        0xCF, // IRET
    ];
    cpu.memory.load(HANDLERS + 0x300, &handler);
    cpu.memory.load(0x90000, &[0xF4]); // target: HLT
                                       // re-read GDTR with the new limit
    cpu.protected_mode_mut().gdtr.limit = 0x67;
    run(&mut cpu, 6); // setup + faulting call
    assert_eq!(cpu.cs, SEL_HANDLERS);
    run(&mut cpu, 5); // handler
    assert_eq!(cpu.cs, SEL_CODE0);
    run(&mut cpu, 2); // restarted call + HLT
    assert_eq!(cpu.cs, SEL_CODE_NP);
    assert!(cpu.is_halted());
}

#[test]
fn interrupt_gate_clears_if_and_iret_restores() {
    let mut cpu = boot_pm(CpuModel::Intel80286);
    let mut code = SETUP0.to_vec();
    code.extend_from_slice(&[0xFB, 0xCD, 0x40, 0x90]); // STI ; INT 40 ; NOP
    cpu.memory.load(CODE0, &code);
    set_idt(&mut cpu, 0x40, 0x0400, 0x86);
    cpu.memory.load(HANDLERS + 0x400, &[0xB0, 0x42, 0xCF]); // MOV AL,42 ; IRET
    run(&mut cpu, 7);
    assert_eq!(cpu.cs, SEL_HANDLERS);
    assert_eq!(cpu.flags & 0x200, 0);
    run(&mut cpu, 2);
    assert_eq!(cpu.cs, SEL_CODE0);
    assert_eq!(cpu.ip, 16);
    assert_ne!(cpu.flags & 0x200, 0);
    assert_eq!(cpu.ax & 0xFF, 0x42);
    assert_eq!(cpu.sp, 0x1000);
}

/// Switch to ring 3 by building an IRET frame at ring 0
fn enter_ring3(cpu: &mut Cpu8086<Mem>, ring3_code: &[u8]) {
    let mut code = SETUP0.to_vec();
    code.extend_from_slice(&[
        0xB8,
        0x30,
        0x00, // MOV AX,30
        0x0F,
        0x00,
        0xD8, // LTR AX
        0x6A,
        SEL_DATA3 as u8, // PUSH 2B (SS)
        0x68,
        0x00,
        0x20, // PUSH 2000 (SP)
        0x68,
        0x02,
        0x02, // PUSH 0202 (FLAGS, IF=1)
        0x6A,
        SEL_CODE3 as u8, // PUSH 23 (CS)
        0x6A,
        0x00, // PUSH 0 (IP)
        0xCF, // IRET
    ]);
    cpu.memory.load(CODE0, &code);
    cpu.memory.load(CODE3, ring3_code);
    run(cpu, 6 + 7);
    assert_eq!(cpu.cpl(), 3);
    assert_eq!(cpu.cs, SEL_CODE3);
    assert_eq!(cpu.ss, SEL_DATA3);
    assert_eq!(cpu.sp, 0x2000);
}

#[test]
fn iret_to_ring3_and_interrupt_switches_to_tss_stack() {
    let mut cpu = boot_pm(CpuModel::Intel80286);
    set_idt(&mut cpu, 0x30, 0x0500, 0xE6); // DPL 3 interrupt gate
    cpu.memory.load(HANDLERS + 0x500, &[0xCF]); // IRET
    enter_ring3(&mut cpu, &[0xCD, 0x30, 0x90]);
    // DS was loaded with a ring 0 selector: invalidated on the way out
    assert_eq!(cpu.ds, 0);
    run(&mut cpu, 1);
    assert_eq!(cpu.cpl(), 0);
    assert_eq!(cpu.ss, SEL_STACK0);
    assert_eq!(cpu.sp, 0x0F00 - 10);
    let base = STACK0 + cpu.sp;
    assert_eq!(cpu.memory.r16(base), 2); // IP
    assert_eq!(cpu.memory.r16(base + 2), SEL_CODE3);
    assert_eq!(cpu.memory.r16(base + 6), 0x2000); // old SP
    assert_eq!(cpu.memory.r16(base + 8), SEL_DATA3); // old SS
    run(&mut cpu, 1);
    assert_eq!(cpu.cpl(), 3);
    assert_eq!(cpu.sp, 0x2000);
    assert_eq!(cpu.ip, 2);
}

#[test]
fn software_int_to_privileged_gate_faults() {
    let mut cpu = boot_pm(CpuModel::Intel80286);
    set_idt(&mut cpu, 0x31, 0x0500, 0x86); // DPL 0 gate
    set_idt(&mut cpu, 13, 0x0600, 0x86);
    cpu.memory.load(HANDLERS + 0x600, &[0xF4]);
    enter_ring3(&mut cpu, &[0xCD, 0x31]);
    run(&mut cpu, 1);
    assert_eq!(cpu.ip, 0x0600);
    // Error code: IDT index with IDT bit
    assert_eq!(cpu.memory.r16(STACK0 + cpu.sp), 0x31 * 8 + 2);
}

#[test]
fn ring3_io_and_cli_fault_with_iopl0() {
    let mut cpu = boot_pm(CpuModel::Intel80286);
    set_idt(&mut cpu, 13, 0x0600, 0x86);
    cpu.memory.load(HANDLERS + 0x600, &[0xF4]);
    enter_ring3(&mut cpu, &[0xE6, 0x80]); // OUT 80,AL
    run(&mut cpu, 1);
    assert_eq!(cpu.ip, 0x0600);
    assert!(cpu.memory.io_writes.is_empty());
}

#[test]
fn call_gate_to_ring0_copies_parameters() {
    let mut cpu = boot_pm(CpuModel::Intel80286);
    // Ring 3: PUSH 1234 ; CALL 3B:0000 ; HLT (HLT at CPL3 faults, so use NOP)
    enter_ring3(
        &mut cpu,
        &[
            0x68,
            0x34,
            0x12,
            0x9A,
            0x00,
            0x00,
            SEL_GATE3 as u8,
            0x00,
            0x90,
        ],
    );
    // Ring 0 gate target at CODE0:0100: MOV BP,SP ; MOV AX,[BP+4] ; RETF 2
    cpu.memory.load(
        CODE0 + 0x100,
        &[0x89, 0xE5, 0x8B, 0x46, 0x04, 0xCA, 0x02, 0x00],
    );
    run(&mut cpu, 2);
    assert_eq!(cpu.cs, SEL_CODE0);
    assert_eq!(cpu.cpl(), 0);
    assert_eq!(cpu.ip, 0x100);
    assert_eq!(cpu.ss, SEL_STACK0);
    run(&mut cpu, 2);
    assert_eq!(cpu.ax & 0xFFFF, 0x1234);
    run(&mut cpu, 1); // RETF 2
    assert_eq!(cpu.cpl(), 3);
    assert_eq!(cpu.cs, SEL_CODE3);
    assert_eq!(cpu.ip, 8);
    assert_eq!(cpu.ss, SEL_DATA3);
    assert_eq!(cpu.sp, 0x2000); // parameter removed by RETF 2
}

#[test]
fn lar_lsl_verr_verw() {
    let mut cpu = boot_pm(CpuModel::Intel80286);
    let mut code = SETUP0.to_vec();
    code.extend_from_slice(&[
        0xBB, 0x10, 0x00, // MOV BX,10
        0x0F, 0x02, 0xC3, // LAR AX,BX
        0x0F, 0x03, 0xCB, // LSL CX,BX
        0x0F, 0x00, 0xE3, // VERR BX
    ]);
    cpu.memory.load(CODE0, &code);
    run(&mut cpu, 7);
    assert_eq!(cpu.ax & 0xFFFF, 0x9300); // accessed bit set by the load
    run(&mut cpu, 1);
    assert_eq!(cpu.cx & 0xFFFF, 0xFFFF);
    run(&mut cpu, 1);
    assert_ne!(cpu.flags & 0x40, 0);
    // VERW on a code segment fails
    cpu.memory
        .load(CODE0 + cpu.ip, &[0xBB, 0x08, 0x00, 0x0F, 0x00, 0xEB]);
    run(&mut cpu, 2);
    assert_eq!(cpu.flags & 0x40, 0);
    // LAR on the null selector fails
    cpu.memory
        .load(CODE0 + cpu.ip, &[0x31, 0xDB, 0x0F, 0x02, 0xC3]);
    run(&mut cpu, 2);
    assert_eq!(cpu.flags & 0x40, 0);
}

#[test]
fn lar_gives_the_high_bits_of_the_limit() {
    let mut cpu = boot_pm(CpuModel::Intel80386);
    let mut code = SETUP0.to_vec();
    code.extend_from_slice(&[
        0xBB, 0x10, 0x00, // MOV BX,10
        0x66, 0x0F, 0x02, 0xC3, // LAR EAX,EBX
    ]);
    cpu.memory.load(CODE0, &code);
    cpu.memory.load(GDT + 0x10 + 6, &[0x12]); // Limit 2xxxxh, AVL
    run(&mut cpu, 7);
    assert_eq!(cpu.ax, 0x0012_9300);
}

#[test]
fn arpl_adjusts_rpl() {
    let mut cpu = boot_pm(CpuModel::Intel80286);
    let mut code = SETUP0.to_vec();
    code.extend_from_slice(&[
        0xB8, 0x10, 0x00, // MOV AX,10
        0xBB, 0x03, 0x00, // MOV BX,3
        0x63, 0xD8, // ARPL AX,BX
    ]);
    cpu.memory.load(CODE0, &code);
    run(&mut cpu, 8);
    assert_eq!(cpu.ax & 0xFFFF, 0x13);
    assert_ne!(cpu.flags & 0x40, 0);
}

#[test]
fn lmsw_cannot_clear_pe() {
    let mut cpu = boot_pm(CpuModel::Intel80286);
    cpu.memory.load(CODE0, &[0x31, 0xC0, 0x0F, 0x01, 0xF0]); // XOR AX,AX ; LMSW AX
    run(&mut cpu, 2);
    assert!(cpu.in_protected_mode());
}

#[test]
fn mov_cr0_returns_to_real_mode_with_cached_base() {
    let mut cpu = boot_pm(CpuModel::Intel80386);
    let mut code = SETUP0.to_vec();
    code.extend_from_slice(&[
        0x0F, 0x20, 0xC0, // MOV EAX,CR0
        0x24, 0xFE, // AND AL,FE
        0x0F, 0x22, 0xC0, // MOV CR0,EAX
        0xA0, 0x00, 0x00, // MOV AL,[0000] (DS still has base DATA0)
        0xB8, 0x00, 0x30, // MOV AX,3000
        0x8E, 0xD8, // MOV DS,AX (real-mode load: base 0x30000)
        0xEA, 0x00, 0x05, 0x00, 0x20, // JMP 2000:0500
    ]);
    cpu.memory.load(CODE0, &code);
    cpu.memory.data[DATA0 as usize] = 0x99;
    cpu.memory.load(0x20500, &[0x90]);
    run(&mut cpu, 5 + 3);
    assert!(!cpu.in_protected_mode());
    run(&mut cpu, 1);
    assert_eq!(cpu.ax & 0xFF, 0x99);
    run(&mut cpu, 3);
    assert_eq!(cpu.cs, 0x2000);
    assert_eq!(cpu.ip, 0x0500);
    assert_eq!(cpu.segment_cache(3).base, 0x30000);
}

/// A null selector leaves the limit as it is: ES has all its 64 KB again in real mode.
#[test]
fn real_mode_after_a_null_selector() {
    let mut cpu = boot_pm(CpuModel::Intel80386);
    let mut code = SETUP0.to_vec();
    code.extend_from_slice(&[
        0x31, 0xC0, 0x8E, 0xC0, // XOR AX,AX; MOV ES,AX
        0x0F, 0x20, 0xC0, 0x24, 0xFE, 0x0F, 0x22, 0xC0, // MOV EAX,CR0; AND AL,FE; MOV CR0,EAX
        0xB8, 0x00, 0x30, 0x8E, 0xC0, // MOV AX,3000; MOV ES,AX
        0x26, 0xC7, 0x06, 0x34, 0x12, 0x78, 0x56, // MOV WORD ES:[1234],5678
    ]);
    cpu.memory.load(CODE0, &code);
    run(&mut cpu, 5 + 8);
    assert!(!cpu.in_protected_mode());
    assert_eq!(cpu.memory.data[0x31234..0x31236], [0x78, 0x56]);
}

#[test]
fn triple_fault_shuts_down() {
    let mut cpu = boot_pm(CpuModel::Intel80286);
    // Empty IDT: any fault cannot be delivered
    cpu.protected_mode_mut().idtr.limit = 0;
    let mut code = SETUP0.to_vec();
    code.extend_from_slice(&[0xB8, 0xF8, 0x07, 0x8E, 0xC0]); // bad ES load
    cpu.memory.load(CODE0, &code);
    run(&mut cpu, 7);
    assert!(cpu.is_shutdown());
}

#[test]
fn real_mode_interrupt_uses_ivt() {
    let mut cpu = Cpu8086::with_model(Mem::new(), CpuModel::Intel80286);
    cpu.memory.load(0x21 * 4, &[0x00, 0x01, 0x00, 0x30]); // 3000:0100
    cpu.memory.load(0x7C00, &[0xCD, 0x21]);
    cpu.cs = 0;
    cpu.ip = 0x7C00;
    cpu.ss = 0;
    cpu.sp = 0x7000;
    cpu.reset_segment_caches();
    cpu.step();
    assert_eq!(cpu.cs, 0x3000);
    assert_eq!(cpu.ip, 0x0100);
    assert_eq!(cpu.memory.r16(0x6FFA), 0x7C02);
}

#[test]
fn io_goes_through_memory_trait() {
    let mut cpu = Cpu8086::with_model(Mem::new(), CpuModel::Intel80286);
    cpu.memory.load(
        0x7C00,
        &[0xB0, 0x11, 0xE6, 0x20, 0xE4, 0x60, 0xBA, 0x21, 0x00, 0xEC],
    );
    cpu.cs = 0;
    cpu.ip = 0x7C00;
    cpu.reset_segment_caches();
    run(&mut cpu, 3);
    assert_eq!(cpu.memory.io_writes, vec![(0x20, 0x11)]);
    assert_eq!(cpu.ax & 0xFF, 0x60);
    run(&mut cpu, 2);
    assert_eq!(cpu.ax & 0xFF, 0x21);
}

#[test]
fn mov_ss_inhibits_interrupts_for_one_instruction() {
    let mut cpu = Cpu8086::with_model(Mem::new(), CpuModel::Intel80286);
    cpu.memory.load(0x7C00, &[0x8E, 0xD0, 0x90, 0x90]); // MOV SS,AX ; NOP ; NOP
    cpu.cs = 0;
    cpu.ip = 0x7C00;
    cpu.flags |= 0x200;
    cpu.reset_segment_caches();
    cpu.step();
    assert!(!cpu.interrupts_enabled());
    cpu.step();
    assert!(cpu.interrupts_enabled());
}

#[test]
fn address_bus_width_per_model() {
    // 8086: 20-bit wrap; 286: 24-bit
    let mut cpu = Cpu8086::with_model(Mem::new(), CpuModel::Intel8086);
    cpu.memory.load(
        0x7C00,
        &[0xB8, 0xFF, 0xFF, 0x8E, 0xD8, 0xC6, 0x06, 0x10, 0x00, 0xAB],
    );
    cpu.cs = 0;
    cpu.ip = 0x7C00;
    run(&mut cpu, 3);
    assert_eq!(cpu.memory.data[0], 0xAB);

    let mut cpu = Cpu8086::with_model(Mem::new(), CpuModel::Intel80286);
    cpu.memory.load(
        0x7C00,
        &[0xB8, 0xFF, 0xFF, 0x8E, 0xD8, 0xC6, 0x06, 0x10, 0x00, 0xAB],
    );
    cpu.cs = 0;
    cpu.ip = 0x7C00;
    run(&mut cpu, 3);
    assert_eq!(cpu.memory.data[0x100000], 0xAB);
}

#[test]
fn cpl_is_zero_after_setting_pe_whatever_cs_rpl() {
    // Real-mode CS = 0x0FF7 (low bits 3). After MOV CR0 sets PE the CPU
    // still runs at CPL 0, so a far jump to a DPL 0 code segment works.
    let mut m = Mem::new();
    let gdt = 0x1000u32;
    m.load(gdt + 8, &desc(0x0FF70, 0xFFFF, 0x9A, 0));
    // GDTR image at 0x900: limit, base
    m.load(0x900, &[0x0F, 0x00, 0x00, 0x10, 0x00, 0x00]);
    // At 0FF7:0000: LGDT [0900]; MOV EAX,CR0; OR AL,1; MOV CR0,EAX; JMP 0008:0020
    m.load(
        0x0FF70,
        &[
            0x0F, 0x01, 0x16, 0x00, 0x09, 0x0F, 0x20, 0xC0, 0x0C, 0x01, 0x0F, 0x22, 0xC0, 0xEA,
            0x20, 0x00, 0x08, 0x00,
        ],
    );
    let mut cpu = Cpu8086::with_model(m, CpuModel::Intel80386);
    cpu.cs = 0x0FF7;
    cpu.ip = 0;
    cpu.ds = 0;
    cpu.reset_segment_caches();
    for _ in 0..5 {
        cpu.step();
    }
    assert_eq!((cpu.cs, cpu.ip), (0x0008, 0x0020));
    assert_eq!(cpu.cpl(), 0);
}

#[test]
fn cr4_tsd_keeps_rdtsc_in_ring0() {
    for (tsd, ip) in [(0, 2), (super::super::CR4_TSD, 0x0600)] {
        let mut cpu = boot_pm(CpuModel::IntelPentium);
        set_idt(&mut cpu, 13, 0x0600, 0x86);
        cpu.memory.load(HANDLERS + 0x600, &[0xF4]);
        cpu.cr4 = tsd;
        enter_ring3(&mut cpu, &[0x0F, 0x31]); // RDTSC
        run(&mut cpu, 1);
        assert_eq!(cpu.ip, ip);
    }
}

#[test]
fn system_instructions_are_only_for_ring0() {
    for code in [
        &[0x0F, 0x08][..],               // INVD
        &[0x0F, 0x09],                   // WBINVD
        &[0x0F, 0x30],                   // WRMSR
        &[0x0F, 0x32],                   // RDMSR
        &[0x0F, 0x01, 0x3E, 0x00, 0x00], // INVLPG [0]
    ] {
        let mut cpu = boot_pm(CpuModel::IntelPentium);
        set_idt(&mut cpu, 13, 0x0600, 0x86);
        cpu.memory.load(HANDLERS + 0x600, &[0xF4]);
        enter_ring3(&mut cpu, code);
        cpu.cx = 0x174;
        cpu.ax = 0x1234;
        run(&mut cpu, 1);
        assert_eq!((cpu.ip, cpu.cpl()), (0x0600, 0), "{code:02X?}");
        assert!(cpu.msrs.is_empty());
    }
}

/// The table of the 80286 LOADALL at 800h, with code at 9000h, data above 1 MB and
/// all other fields different from each other
fn loadall_table(msw: u16) -> [u8; 0x66] {
    let mut table = [0; 0x66];
    let mut word = |at: usize, value: u16| table[at..at + 2].copy_from_slice(&value.to_le_bytes());
    word(0x06, msw);
    word(0x16, 0x0030); // TR
    word(0x18, 0x0003); // flags: carry
    word(0x1A, 0x0010); // IP
    word(0x1C, 0x0028); // LDTR
    for (i, selector) in [0x1111, 0x2222, 0x0900, 0x4444].into_iter().enumerate() {
        word(0x1E + 2 * i, selector); // DS, SS, CS, ES
    }
    for i in 0..8 {
        word(0x26 + 2 * i, 0xA000 + i as u16); // DI, SI, BP, SP, BX, DX, CX, AX
    }
    let caches = [
        (0x04_0000u32, 0x93u8, 0xFFFFu16), // ES
        (0x00_9000, 0x9B, 0xFFFF),         // CS
        (0x05_0000, 0x93, 0xFFFF),         // SS
        (0x18_0000, 0x93, 0xFFFF),         // DS
        (0x01_2345, 0x00, 0x0123),         // GDT
        (0x02_0000, 0x82, 0x0077),         // LDT
        (0x03_4567, 0x00, 0x0456),         // IDT
        (0x03_0000, 0x83, 0x002B),         // TSS
    ];
    for (i, (base, access, limit)) in caches.into_iter().enumerate() {
        let at = 0x36 + 6 * i;
        table[at..at + 3].copy_from_slice(&base.to_le_bytes()[..3]);
        table[at + 3] = access;
        table[at + 4..at + 6].copy_from_slice(&limit.to_le_bytes());
    }
    table
}

#[test]
fn loadall_reaches_extended_memory_from_real_mode() {
    let mut cpu = Cpu8086::with_model(Mem::new(), CpuModel::Intel80286);
    cpu.memory.load(0x800, &loadall_table(0));
    cpu.memory.load(0x7C00, &[0x0F, 0x05]);
    // MOV AL,[0005] ; MOV ES:[DI],AL
    cpu.memory
        .load(0x9010, &[0xA0, 0x05, 0x00, 0x26, 0x88, 0x05]);
    cpu.memory.load(0x18_0005, &[0x5A]);
    (cpu.cs, cpu.ip) = (0, 0x7C00);
    cpu.reset_segment_caches();
    run(&mut cpu, 1);
    assert!(!cpu.in_protected_mode());
    assert_eq!((cpu.cs, cpu.ip, cpu.flags), (0x0900, 0x0010, 0x0003));
    assert_eq!(
        (cpu.ds, cpu.ss, cpu.es, cpu.di, cpu.si, cpu.bp, cpu.sp),
        (0x1111, 0x2222, 0x4444, 0xA000, 0xA001, 0xA002, 0xA003)
    );
    assert_eq!(
        (cpu.bx, cpu.dx, cpu.cx, cpu.ax),
        (0xA004, 0xA005, 0xA006, 0xA007)
    );
    let state = &cpu.protected_mode;
    assert_eq!((state.gdtr.base, state.gdtr.limit), (0x01_2345, 0x0123));
    assert_eq!((state.idtr.base, state.idtr.limit), (0x03_4567, 0x0456));
    assert_eq!((state.ldtr, state.tr), (0x0028, 0x0030));
    run(&mut cpu, 2);
    assert_eq!(cpu.memory.data[0x04_A000], 0x5A);
}

#[test]
fn loadall_enters_but_does_not_leave_protected_mode() {
    let mut cpu = Cpu8086::with_model(Mem::new(), CpuModel::Intel80286);
    cpu.memory.load(0x800, &loadall_table(1));
    cpu.memory.load(0x7C00, &[0x0F, 0x05]);
    (cpu.cs, cpu.ip) = (0, 0x7C00);
    cpu.reset_segment_caches();
    run(&mut cpu, 1);
    assert!(cpu.in_protected_mode());

    let mut cpu = boot_pm(CpuModel::Intel80286);
    cpu.memory.load(0x800, &loadall_table(0));
    cpu.memory.load(CODE0, &[0x0F, 0x05]);
    run(&mut cpu, 1);
    assert_eq!(cpu.ip, 0x0010);
    assert!(cpu.in_protected_mode());
}

#[test]
fn later_processors_have_no_loadall() {
    let mut cpu = boot_pm(CpuModel::Intel80386);
    cpu.memory.load(0x800, &loadall_table(0));
    cpu.memory.load(CODE0, &[0x0F, 0x05]);
    run(&mut cpu, 1);
    assert_eq!((cpu.cs, cpu.ip), (SEL_HANDLERS, 0xFF00));
}
