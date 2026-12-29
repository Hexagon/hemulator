//! 80386 system features: 32-bit code/stack segments, paging and hardware
//! task switching. Each test enters protected mode with flat 4 GB segments
//! (code 08h with D = 1, data 10h with B = 1) and runs 32-bit code at 10000h.

use crate::cpu_8086::{Cpu8086, CpuModel, Memory8086};

/// 2MB flat memory
pub(super) struct Mem {
    data: Vec<u8>,
}

impl Mem {
    pub(super) fn load(&mut self, addr: u32, bytes: &[u8]) {
        self.data[addr as usize..addr as usize + bytes.len()].copy_from_slice(bytes);
    }
    pub(super) fn r8(&self, addr: u32) -> u8 {
        self.data[addr as usize]
    }
    pub(super) fn r32(&self, addr: u32) -> u32 {
        u32::from_le_bytes(
            self.data[addr as usize..addr as usize + 4]
                .try_into()
                .unwrap(),
        )
    }
    pub(super) fn w32(&mut self, addr: u32, v: u32) {
        self.load(addr, &v.to_le_bytes());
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

const GDT: u32 = 0x1000;
pub(super) const IDT: u32 = 0x2000;
pub(super) const CODE: u32 = 0x10000;
pub(super) const HANDLER: u32 = 0x30000;
const TSS_A: u32 = 0x60000;
const TSS_B: u32 = 0x61000;
const TASK_B: u32 = 0x20000;
pub(super) const PD: u32 = 0x80000;
pub(super) const PT0: u32 = 0x81000;
const PT1: u32 = 0x82000;

/// Enter protected mode and run `code` at 10000h until a HLT
fn flat32(code: &[u8]) -> Cpu8086<Mem> {
    flat32_with(|_| {}, code)
}

/// Like `flat32`, with `setup` run on the memory before execution starts
pub(super) fn flat32_with(setup: impl FnOnce(&mut Cpu8086<Mem>), code: &[u8]) -> Cpu8086<Mem> {
    let mut cpu = Cpu8086::with_model(
        Mem {
            data: vec![0; 0x20_0000],
        },
        CpuModel::Intel80486,
    );
    let gdt = [
        [0; 8],
        desc(0, 0xFFFFF, 0x9A, 0xC),    // 08: code, 4GB, D=1
        desc(0, 0xFFFFF, 0x92, 0xC),    // 10: data, 4GB, B=1
        desc(TSS_A, 0x67, 0x89, 0),     // 18: 386 TSS A
        desc(TSS_B, 0x67, 0x89, 0),     // 20: 386 TSS B
        desc(0x40000, 0xFFFF, 0x92, 0), // 28: 16-bit data at 40000h
    ];
    for (i, e) in gdt.iter().enumerate() {
        cpu.memory.load(GDT + i as u32 * 8, e);
    }
    cpu.memory
        .load(0x600, &[0x2F, 0x00, 0x00, 0x10, 0x00, 0x00]);
    cpu.memory
        .load(0x606, &[0xFF, 0x07, 0x00, 0x20, 0x00, 0x00]);
    // #PF (14): 32-bit interrupt gate to 08:HANDLER
    let pf = [
        HANDLER as u8,
        (HANDLER >> 8) as u8,
        0x08,
        0x00,
        0x00,
        0x8E,
        (HANDLER >> 16) as u8,
        (HANDLER >> 24) as u8,
    ];
    // #UD (6), #NM (7) and #PF (14) all go to the HLT at HANDLER
    for v in [6u32, 7, 14] {
        cpu.memory.load(IDT + v * 8, &pf);
    }
    // Real-mode stub: LGDT, LIDT, set PE, JMP FAR 08:00010000
    cpu.memory.load(
        0x7C00,
        &[
            0x0F, 0x01, 0x16, 0x00, 0x06, // lgdt [0600h]
            0x0F, 0x01, 0x1E, 0x06, 0x06, // lidt [0606h]
            0x0F, 0x20, 0xC0, // mov eax,cr0
            0x0C, 0x01, // or al,1
            0x0F, 0x22, 0xC0, // mov cr0,eax
            0x66, 0xEA, 0x00, 0x00, 0x01, 0x00, 0x08, 0x00, // jmp 08:00010000
        ],
    );
    // 32-bit prologue: flat DS/ES/SS, ESP = 90000h
    let mut prog = vec![
        0xB8, 0x10, 0x00, 0x00, 0x00, // mov eax,10h
        0x8E, 0xD8, // mov ds,ax
        0x8E, 0xC0, // mov es,ax
        0x8E, 0xD0, // mov ss,ax
        0xBC, 0x00, 0x00, 0x09, 0x00, // mov esp,90000h
    ];
    prog.extend_from_slice(code);
    prog.push(0xF4); // hlt
    cpu.memory.load(CODE, &prog);
    cpu.memory.load(HANDLER, &[0xF4]);
    setup(&mut cpu);
    cpu.cs = 0;
    cpu.ip = 0x7C00;
    for _ in 0..10_000 {
        if cpu.halted {
            break;
        }
        cpu.step();
    }
    cpu
}

#[test]
fn code32_uses_32_bit_operands_without_prefix() {
    let cpu = flat32(&[
        0xB8, 0x78, 0x56, 0x34, 0x12, // mov eax,12345678h
        0xBB, 0xFF, 0xFF, 0xFF, 0xFF, // mov ebx,-1
        0x66, 0xBB, 0x34, 0x12, // mov bx,1234h (66 selects 16 bits)
    ]);
    assert!(cpu.code32());
    assert_eq!(cpu.ax, 0x1234_5678);
    assert_eq!(cpu.bx, 0xFFFF_1234);
}

#[test]
fn flat_segments_reach_offsets_above_64k() {
    let cpu = flat32(&[
        0xC7, 0x05, 0x56, 0x34, 0x12, 0x00, 0xBE, 0xBA, 0xFE,
        0xCA, // mov dword [123456h],CAFEBABEh
        0x8B, 0x0D, 0x56, 0x34, 0x12, 0x00, // mov ecx,[123456h]
        0x51, // push ecx
    ]);
    assert_eq!(cpu.memory.r32(0x12_3456), 0xCAFE_BABE);
    assert_eq!(cpu.cx, 0xCAFE_BABE);
    // 32-bit stack: ESP keeps its high bits
    assert_eq!(cpu.sp, 0x8_FFFC);
    assert_eq!(cpu.memory.r32(0x8_FFFC), 0xCAFE_BABE);
}

#[test]
fn call_and_ret_use_32_bit_eip() {
    // call +5 / hlt / ...: the callee at +5 returns, EIP continues past
    let cpu = flat32(&[
        0xE8, 0x06, 0x00, 0x00, 0x00, // call $+11
        0xB9, 0x01, 0x00, 0x00, 0x00, // mov ecx,1
        0xF4, // hlt
        0xBA, 0x02, 0x00, 0x00, 0x00, // mov edx,2
        0xC3, // ret
    ]);
    assert_eq!(cpu.dx, 2);
    assert_eq!(cpu.cx, 1);
    assert_eq!(cpu.sp, 0x9_0000);
}

#[test]
fn shift_immediate_follows_displacement() {
    // C1 /4 with a disp32: the count byte comes after the displacement
    let mut code = vec![
        0xC7, 0x05, 0x00, 0x00, 0x02, 0x00, 0x03, 0x00, 0x00, 0x00, // mov dword [20000h],3
        0xC1, 0x25, 0x00, 0x00, 0x02, 0x00, 0x04, // shl dword [20000h],4
        0xC0, 0x05, 0x00, 0x00, 0x02, 0x00, 0x01, // rol byte [20000h],1
    ];
    code.extend_from_slice(&[0xB9, 0x07, 0x00, 0x00, 0x00]); // mov ecx,7
    let cpu = flat32(&code);
    assert_eq!(cpu.memory.r32(0x2_0000), 0x60);
    assert_eq!(cpu.cx, 7, "decoding continued after the immediate");
}

/// Page tables: identity map the first 4MB except page 40000h (not
/// present) and page 41000h (read-only); map 400000h-400FFFh to 50000h.
fn setup_paging(cpu: &mut Cpu8086<Mem>) {
    cpu.memory.w32(PD, PT0 | 0x07);
    cpu.memory.w32(PD + 4, PT1 | 0x07);
    for i in 0..1024u32 {
        cpu.memory.w32(PT0 + i * 4, (i << 12) | 0x03);
    }
    cpu.memory.w32(PT0 + 0x40 * 4, 0);
    cpu.memory.w32(PT0 + 0x41 * 4, 0x41000 | 0x01);
    cpu.memory.w32(PT1, 0x50000 | 0x03);
}

const ENABLE_PAGING: [u8; 19] = [
    0xB8, 0x00, 0x00, 0x08, 0x00, // mov eax,PD
    0x0F, 0x22, 0xD8, // mov cr3,eax
    0x0F, 0x20, 0xC0, // mov eax,cr0
    0x0D, 0x00, 0x00, 0x00, 0x80, // or eax,80000000h
    0x0F, 0x22, 0xC0, // mov cr0,eax
];

fn paged(code: &[u8]) -> Cpu8086<Mem> {
    let mut prog = ENABLE_PAGING.to_vec();
    prog.extend_from_slice(code);
    flat32_with(setup_paging, &prog)
}

#[test]
fn paging_translates_and_sets_accessed_and_dirty() {
    let cpu = paged(&[
        0xC7, 0x05, 0x10, 0x00, 0x40, 0x00, 0x44, 0x33, 0x22,
        0x11, // mov dword [400010h],11223344h
        0x8B, 0x1D, 0x10, 0x00, 0x40, 0x00, // mov ebx,[400010h]
    ]);
    assert!(cpu.paging());
    assert_eq!(
        cpu.memory.r32(0x5_0010),
        0x1122_3344,
        "linear 400010h is physical 50010h"
    );
    assert_eq!(cpu.bx, 0x1122_3344);
    assert_ne!(cpu.memory.r32(PD + 4) & 0x20, 0, "PDE accessed");
    assert_eq!(cpu.memory.r32(PT1) & 0x60, 0x60, "PTE accessed and dirty");
    // A page only read is accessed but not dirty
    assert_eq!(
        cpu.memory.r32(PT0 + 0x10 * 4) & 0x60,
        0x20,
        "code page accessed, clean"
    );
}

#[test]
fn page_fault_reports_cr2_and_error_code_and_restarts_cleanly() {
    let cpu = paged(&[
        0xB8, 0x05, 0x00, 0x00, 0x00, // mov eax,5
        0x03, 0x05, 0x08, 0x00, 0x04, 0x00, // add eax,[40008h] -> #PF (not present)
    ]);
    // Handler at 30000h is HLT: the fault frame is on the stack
    assert_eq!(cpu.ip, HANDLER + 1);
    assert_eq!(cpu.cr2, 0x4_0008);
    assert_eq!(
        cpu.memory.r32(cpu.sp),
        0,
        "error code: not present, read, supervisor"
    );
    assert_eq!(
        cpu.memory.r32(cpu.sp + 4),
        CODE + 16 + 19 + 5,
        "EIP of the faulting ADD"
    );
    assert_eq!(cpu.ax, 5, "EAX unchanged by the faulting instruction");
}

/// The second push of a transfer hits a page that is not there. The system
/// loads the page and restarts the instruction, which has to find CS and the
/// stack as they were.
#[test]
fn page_fault_in_a_far_call_leaves_cs_alone() {
    let mut cpu = paged(&[]);
    // Another flat code segment
    cpu.memory.load(GDT + 0x28, &desc(0, 0xFFFFF, 0x9A, 0xC));
    cpu.sp = 0x4_1004;
    let (ip, caches) = (cpu.ip, cpu.seg_cache);
    cpu.far_call(0x28, 0x1234, true);
    assert!(cpu.pending_fault.is_some());
    assert_eq!((cpu.cs, cpu.ip, cpu.sp), (0x08, ip, 0x4_1004));
    assert_eq!(cpu.seg_cache, caches);

    // With the page there it goes through
    cpu.pending_fault = None;
    cpu.memory.w32(PT0 + 0x40 * 4, 0x4_0003);
    cpu.far_call(0x28, 0x1234, true);
    assert!(cpu.pending_fault.is_none());
    assert_eq!((cpu.cs, cpu.ip, cpu.sp), (0x28, 0x1234, 0x4_0FFC));
    assert_eq!(cpu.memory.r32(0x4_0FFC), ip);
}

/// A return address that starts on a page which is there and ends on one
/// that is not
#[test]
fn page_fault_in_a_far_return_leaves_cs_alone() {
    let mut cpu = paged(&[]);
    cpu.memory.w32(PT0 + 0x42 * 4, 0);
    cpu.memory.w32(0x4_1FFC, 0x1234);
    for interrupt in [false, true] {
        cpu.pending_fault = None;
        cpu.sp = 0x4_1FFC;
        let ip = cpu.ip;
        if interrupt {
            cpu.interrupt_return(true);
        } else {
            cpu.far_return(0, true);
        }
        let fault = cpu.pending_fault.expect("page fault");
        assert_eq!(fault.vector, 14);
        assert_eq!((cpu.cs, cpu.ip, cpu.sp), (0x08, ip, 0x4_1FFC));
    }
}

#[test]
fn write_to_read_only_page_faults_with_wp() {
    let cpu = paged(&[
        0x0F, 0x20, 0xC0, // mov eax,cr0
        0x0D, 0x00, 0x00, 0x01, 0x00, // or eax,10000h (WP)
        0x0F, 0x22, 0xC0, // mov cr0,eax
        0xC6, 0x05, 0x00, 0x10, 0x04, 0x00, 0x99, // mov byte [41000h],99h
    ]);
    assert_eq!(cpu.ip, HANDLER + 1);
    assert_eq!(cpu.cr2, 0x4_1000);
    assert_eq!(cpu.memory.r32(cpu.sp), 0x3, "present + write");
    assert_eq!(cpu.memory.data[0x4_1000], 0, "write suppressed");
}

#[test]
fn supervisor_write_to_read_only_page_without_wp_succeeds() {
    let cpu = paged(&[
        0xC6, 0x05, 0x00, 0x10, 0x04, 0x00, 0x99, // mov byte [41000h],99h
    ]);
    assert_eq!(cpu.memory.data[0x4_1000], 0x99);
}

/// Task B: EIP = TASK_B, EBX = B0B0B0B0h, flat segments
fn setup_task_b(cpu: &mut Cpu8086<Mem>) {
    cpu.memory.w32(TSS_B + 0x20, TASK_B);
    cpu.memory.w32(TSS_B + 0x24, 0x0002);
    cpu.memory.w32(TSS_B + 0x34, 0xB0B0_B0B0);
    cpu.memory.w32(TSS_B + 0x38, 0x8_0000);
    for (off, sel) in [(0x48, 0x10), (0x4C, 0x08), (0x50, 0x10), (0x54, 0x10)] {
        cpu.memory.w32(TSS_B + off, sel);
    }
}

fn run_tasks(code: &[u8], task_b: &[u8]) -> Cpu8086<Mem> {
    let mut prog = vec![
        0x66, 0xB8, 0x18, 0x00, // mov ax,18h
        0x0F, 0x00, 0xD8, // ltr ax
    ];
    prog.extend_from_slice(code);
    let task_b = task_b.to_vec();
    flat32_with(
        move |cpu| {
            setup_task_b(cpu);
            cpu.memory.load(TASK_B, &task_b);
        },
        &prog,
    )
}

#[test]
fn jmp_to_tss_switches_tasks() {
    let cpu = run_tasks(
        &[
            0xBB, 0xAA, 0xAA, 0xAA, 0xAA, // mov ebx,AAAAAAAAh
            0xEA, 0x00, 0x00, 0x00, 0x00, 0x20, 0x00, // jmp 20:0
        ],
        &[0xF4],
    );
    assert_eq!(cpu.ip, TASK_B + 1);
    assert_eq!(cpu.bx, 0xB0B0_B0B0);
    assert_eq!(cpu.sp, 0x8_0000);
    assert_eq!(cpu.protected_mode.tr, 0x20);
    // Outgoing state saved, busy bits moved, CR0.TS set
    assert_eq!(cpu.memory.r32(TSS_A + 0x34), 0xAAAA_AAAA);
    assert_eq!(
        cpu.memory.r32(TSS_A + 0x20),
        CODE + 16 + 7 + 5 + 7,
        "EIP after the JMP"
    );
    assert_eq!(
        cpu.memory.data[(GDT + 0x18 + 5) as usize],
        0x89,
        "A available"
    );
    assert_eq!(cpu.memory.data[(GDT + 0x20 + 5) as usize], 0x8B, "B busy");
    assert_ne!(cpu.protected_mode.msw & 0x08, 0);
}

#[test]
fn call_to_tss_nests_and_iret_returns() {
    let cpu = run_tasks(
        &[
            0x9A, 0x00, 0x00, 0x00, 0x00, 0x20, 0x00, // call 20:0
            0xB9, 0x11, 0x00, 0x00, 0x00, // mov ecx,11h (back in task A)
        ],
        &[
            0xBA, 0x22, 0x00, 0x00, 0x00, // mov edx,22h
            0xCF, // iret (NT set: back to task A)
        ],
    );
    assert_eq!(
        cpu.memory.r32(TSS_B + 0x30),
        0x22,
        "task B ran (EDX saved in its TSS)"
    );
    assert_eq!(cpu.dx, 0, "task A's own EDX restored");
    assert_eq!(cpu.cx, 0x11, "task A resumed after the CALL");
    assert_eq!(cpu.protected_mode.tr, 0x18);
    assert_eq!(cpu.memory.data[TSS_B as usize], 0x18, "back link to A");
    assert_eq!(cpu.flags & 0x4000, 0, "NT clear in task A");
    assert_eq!(
        cpu.memory.r32(TSS_B + 0x24) & 0x4000,
        0,
        "B saved without NT"
    );
    assert_eq!(
        cpu.memory.data[(GDT + 0x20 + 5) as usize],
        0x89,
        "B available"
    );
    assert_eq!(cpu.memory.data[(GDT + 0x18 + 5) as usize], 0x8B, "A busy");
}

#[test]
fn sixteen_bit_data_segment_keeps_16_bit_stack() {
    // SS = 28h (B = 0): pushes use SP and wrap within 64K
    let cpu = flat32(&[
        0x66, 0xB8, 0x28, 0x00, // mov ax,28h
        0x8E, 0xD0, // mov ss,ax
        0xBC, 0x04, 0x00, 0x01, 0x00, // mov esp,10004h
        0x6A, 0x7F, // push 7Fh
        0x6A, 0x7E, // push 7Eh (wraps below 0)
    ]);
    assert!(!cpu.stack32());
    assert_eq!(cpu.sp & 0xFFFF, 0xFFFC);
    assert_eq!(cpu.memory.r32(0x4_0000 + 0xFFFC), 0x7E);
}

#[test]
fn esc_consumes_its_memory_operand() {
    // Without a coprocessor and with CR0.EM clear, FLD dword [disp32] does
    // nothing, but the displacement must be skipped
    let cpu = flat32(&[
        0xD9, 0x05, 0x00, 0x00, 0x02, 0x00, // fld dword [20000h]
        0xDD, 0x5C, 0x24, 0x08, // fstp qword [esp+8]
        0xB9, 0x07, 0x00, 0x00, 0x00, // mov ecx,7
    ]);
    assert_eq!(cpu.cx, 7);
    assert_eq!(cpu.ip, CODE + 16 + 15 + 1);
}

#[test]
fn esc_with_em_raises_device_not_available() {
    let cpu = flat32(&[
        0x0F, 0x20, 0xC0, // mov eax,cr0
        0x0C, 0x04, // or al,4 (EM)
        0x0F, 0x22, 0xC0, // mov cr0,eax
        0xD9, 0x05, 0x00, 0x00, 0x02, 0x00, // fld dword [20000h] -> #NM
    ]);
    assert_eq!(cpu.ip, HANDLER + 1);
    assert_eq!(
        cpu.memory.r32(cpu.sp),
        CODE + 16 + 8,
        "fault EIP is the ESC"
    );
}

#[test]
fn wait_with_mp_and_ts_raises_device_not_available() {
    let cpu = flat32(&[
        0x0F, 0x20, 0xC0, // mov eax,cr0
        0x0C, 0x0A, // or al,0Ah (MP, TS)
        0x0F, 0x22, 0xC0, // mov cr0,eax
        0x9B, // wait -> #NM
    ]);
    assert_eq!(cpu.ip, HANDLER + 1);
    assert_eq!(cpu.memory.r32(cpu.sp), CODE + 16 + 8);
}

#[test]
fn cpuid_is_undefined_before_the_pentium() {
    let cpu = flat32(&[0x0F, 0xA2]);
    assert_eq!(cpu.ip, HANDLER + 1);
    assert_eq!(cpu.memory.r32(cpu.sp), CODE + 16);
}

#[test]
fn popfd_sets_ac_on_486_but_not_id() {
    let cpu = flat32(&[
        0x9C, // pushfd
        0x58, // pop eax
        0x0D, 0x00, 0x00, 0x24, 0x00, // or eax,240000h (ID, AC)
        0x50, // push eax
        0x9D, // popfd
        0x9C, // pushfd
        0x5B, // pop ebx
    ]);
    assert_ne!(cpu.bx & 0x4_0000, 0, "AC settable on a 486");
    assert_eq!(cpu.bx & 0x20_0000, 0, "no ID bit (no CPUID)");
}

/// Run `code` in ring 0 on `model`, with EAX = `eax` at the start
fn system_code(model: CpuModel, eax: u32, code: &[u8]) -> Cpu8086<Mem> {
    let mut program = vec![0xB8];
    program.extend(eax.to_le_bytes()); // mov eax,...
    program.extend(code);
    // #GP (13) goes to the same HLT as #UD, but with an error code
    flat32_with(
        |cpu| {
            cpu.set_model(model);
            let gate: Vec<u8> = (0..8).map(|i| cpu.memory.read(IDT + 6 * 8 + i)).collect();
            cpu.memory.load(IDT + 13 * 8, &gate);
        },
        &program,
    )
}

const WRITE_AND_READ_CR4: [u8; 6] = [
    0x0F, 0x22, 0xE0, // mov cr4,eax
    0x0F, 0x20, 0xE3, // mov ebx,cr4
];

#[test]
fn the_pentium_has_cr4() {
    for model in [CpuModel::IntelPentium, CpuModel::IntelPentiumMMX] {
        let mut cpu = system_code(model, 0x5F, &WRITE_AND_READ_CR4);
        assert_eq!(cpu.bx, 0x5F);
        assert_ne!(cpu.ip, HANDLER + 1);
        cpu.reset();
        assert_eq!(cpu.cr4, 0);
    }
}

#[test]
fn cr4_faults_on_older_models_and_reserved_bits() {
    // #UD has no error code, #GP pushes one
    for (model, value, pushed) in [
        (CpuModel::Intel80486, 0, 12),
        (CpuModel::IntelPentium, 0x20, 16),
    ] {
        let cpu = system_code(model, value, &WRITE_AND_READ_CR4);
        assert_eq!(cpu.ip, HANDLER + 1, "{model:?}");
        assert_eq!(cpu.sp, 0x9_0000 - pushed, "{model:?}");
        assert_eq!(cpu.cr4, 0);
    }
}
