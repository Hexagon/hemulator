//! Virtual-8086 mode: entry by IRETD, real-mode addressing at CPL 3,
//! IOPL-sensitive instructions, the TSS I/O permission bitmap and the ring 0
//! interrupt frame with the V86 segment registers (80386 PRM chapter 15).
//!
//! A 32-bit ring 0 monitor at 10000h loads TR and IRETDs into V86 code at
//! 2000:0000 with DS=3000h, ES=3800h, FS=4000h, GS=5000h, SS:SP=2800:FFF0.
//! Interrupts and exceptions use the ring 0 stack at ESP0 = 80000h.

use crate::cpu_8086::{Cpu8086, CpuModel, Memory8086};

struct Mem {
    data: Vec<u8>,
    io_writes: Vec<u16>,
}

impl Mem {
    fn load(&mut self, addr: u32, bytes: &[u8]) {
        self.data[addr as usize..addr as usize + bytes.len()].copy_from_slice(bytes);
    }
    fn r32(&self, addr: u32) -> u32 {
        u32::from_le_bytes(
            self.data[addr as usize..addr as usize + 4]
                .try_into()
                .unwrap(),
        )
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
    fn io_write(&mut self, port: u16, _val: u8) {
        self.io_writes.push(port);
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

fn gate(offset: u32, access: u8) -> [u8; 8] {
    [
        offset as u8,
        (offset >> 8) as u8,
        0x08,
        0x00,
        0x00,
        access,
        (offset >> 16) as u8,
        (offset >> 24) as u8,
    ]
}

const GDT: u32 = 0x1000;
const IDT: u32 = 0x2000;
const CODE: u32 = 0x10000;
const V86_CODE: u32 = 0x20000;
const TSS: u32 = 0x60000;
const ESP0: u32 = 0x80000;
const COUNT: u32 = 0x7000;
/// Default handler for every vector: HLT
const H_HLT: u32 = 0x30000;
/// INT 30h (trap gate, DPL 3)
const H_INT: u32 = 0x30100;
/// #UD
const H_UD: u32 = 0x30200;
/// #GP handler that skips a one-byte instruction and returns to V86
const H_SKIP: u32 = 0x30300;

const VM: u32 = 0x2_0000;
const IF: u32 = 0x200;
const IOPL3: u32 = 0x3000;

struct Setup {
    eflags: u32,
    /// Ports whose bitmap bit is clear (allowed)
    allowed_ports: Vec<u16>,
    /// #GP goes to the skipping monitor handler instead of HLT
    skip_gp: bool,
    /// Bytes placed at the V86 stack top (2800:FFF0)
    v86_stack: Vec<u8>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            eflags: VM | 0x2,
            allowed_ports: vec![],
            skip_gp: false,
            v86_stack: vec![],
        }
    }
}

fn boot(setup: Setup, v86_code: &[u8]) -> Cpu8086<Mem> {
    let mut cpu = start(setup, v86_code);
    run(&mut cpu, 10_000);
    cpu
}

/// The machine just before its first instruction
fn start(setup: Setup, v86_code: &[u8]) -> Cpu8086<Mem> {
    let mut cpu = Cpu8086::with_model(
        Mem {
            data: vec![0; 0x20_0000],
            io_writes: vec![],
        },
        CpuModel::Intel80386,
    );
    let gdt = [
        [0; 8],
        desc(0, 0xFFFFF, 0x9A, 0xC),       // 08: code, 4GB, D=1
        desc(0, 0xFFFFF, 0x92, 0xC),       // 10: data, 4GB, B=1
        desc(TSS, 0x68 + 0x2000, 0x89, 0), // 18: 386 TSS with full I/O bitmap
    ];
    for (i, e) in gdt.iter().enumerate() {
        cpu.memory.load(GDT + i as u32 * 8, e);
    }
    cpu.memory
        .load(0x600, &[0x1F, 0x00, 0x00, 0x10, 0x00, 0x00]);
    cpu.memory
        .load(0x606, &[0xFF, 0x07, 0x00, 0x20, 0x00, 0x00]);
    for v in 0..256u32 {
        cpu.memory.load(IDT + v * 8, &gate(H_HLT, 0x8E));
    }
    cpu.memory.load(IDT + 0x30 * 8, &gate(H_INT, 0xEF));
    cpu.memory.load(IDT + 6 * 8, &gate(H_UD, 0x8E));
    if setup.skip_gp {
        cpu.memory.load(IDT + 13 * 8, &gate(H_SKIP, 0x8E));
    }
    cpu.memory.load(H_HLT, &[0xF4]);
    cpu.memory.load(H_INT, &[0xF4]);
    cpu.memory.load(H_UD, &[0xF4]);
    cpu.memory.load(
        H_SKIP,
        &[
            0x83, 0xC4, 0x04, // add esp,4 (error code)
            0xFF, 0x04, 0x24, // inc dword [esp] (EIP past the instruction)
            0x36, 0xFF, 0x05, 0x00, 0x70, 0x00, 0x00, // inc dword [ss:7000h]
            0xCF, // iretd
        ],
    );

    // TSS: SS0:ESP0, I/O map base 68h, bitmap all denied except listed
    cpu.memory.load(TSS + 4, &ESP0.to_le_bytes());
    cpu.memory.load(TSS + 8, &[0x10, 0x00]);
    cpu.memory.load(TSS + 0x66, &[0x68, 0x00]);
    for i in 0..0x2001u32 {
        cpu.memory.data[(TSS + 0x68 + i) as usize] = 0xFF;
    }
    for p in setup.allowed_ports {
        cpu.memory.data[(TSS + 0x68 + (p as u32 >> 3)) as usize] &= !(1 << (p & 7));
    }

    // Real mode: LGDT, LIDT, PE, JMP FAR 08:00010000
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
    // Ring 0 monitor: flat segments, LTR, IRETD into V86
    let mut prog = vec![
        0xB8, 0x10, 0x00, 0x00, 0x00, // mov eax,10h
        0x8E, 0xD8, 0x8E, 0xC0, 0x8E, 0xD0, // mov ds/es/ss,ax
        0xBC, 0x00, 0x00, 0x09, 0x00, // mov esp,90000h
        0x66, 0xB8, 0x18, 0x00, // mov ax,18h
        0x0F, 0x00, 0xD8, // ltr ax
    ];
    // GS, FS, DS, ES, SS, ESP, EFLAGS, CS, EIP
    for v in [
        0x5000,
        0x4000,
        0x3000,
        0x3800,
        0x2800,
        0xFFF0,
        setup.eflags,
        0x2000,
        0,
    ] {
        prog.push(0x68); // push imm32
        prog.extend_from_slice(&u32::to_le_bytes(v));
    }
    prog.push(0xCF); // iretd
    cpu.memory.load(CODE, &prog);
    cpu.memory.load(V86_CODE, v86_code);
    cpu.memory.load(0x2_8000 + 0xFFF0, &setup.v86_stack);
    cpu.cs = 0;
    cpu.ip = 0x7C00;
    cpu
}

fn run(cpu: &mut Cpu8086<Mem>, steps: usize) {
    for _ in 0..steps {
        if cpu.halted {
            break;
        }
        cpu.step();
    }
}

/// Dword `n` below ESP0 on the ring 0 stack (1 = pushed GS)
fn frame(cpu: &Cpu8086<Mem>, n: u32) -> u32 {
    cpu.memory.r32(ESP0 - 4 * n)
}

/// Frame slots below ESP0
const F_GS: u32 = 1;
const F_FS: u32 = 2;
const F_DS: u32 = 3;
const F_ES: u32 = 4;
const F_SS: u32 = 5;
const F_ESP: u32 = 6;
const F_EFLAGS: u32 = 7;
const F_CS: u32 = 8;
const F_EIP: u32 = 9;
const F_ERR: u32 = 10;

/// Stopped in the HLT handler at `handler` after leaving V86
fn assert_in_handler(cpu: &Cpu8086<Mem>, handler: u32) {
    assert!(cpu.halted, "CPU halted in a handler");
    assert!(!cpu.in_v86_mode(), "VM cleared by the interrupt");
    assert_eq!(cpu.cs, 0x08);
    assert_eq!(cpu.ip, handler + 1);
}

#[test]
fn v86_uses_real_mode_addressing_and_exits_with_segment_frame() {
    let cpu = boot(
        Setup::default(),
        &[
            0xC6, 0x06, 0x10, 0x00, 0x5A, // mov byte [10h],5Ah (DS=3000h)
            0x26, 0xC6, 0x06, 0x20, 0x00, 0xA5, // mov byte [es:20h],0A5h
            0xF4, // hlt: privileged at CPL 3 -> #GP(0)
        ],
    );
    assert_eq!(cpu.memory.data[0x3_0010], 0x5A);
    assert_eq!(cpu.memory.data[0x3_8020], 0xA5);
    assert_in_handler(&cpu, H_HLT);
    assert_eq!(frame(&cpu, F_ERR), 0);
    assert_eq!(frame(&cpu, F_EIP), 11, "EIP of the HLT");
    assert_eq!(frame(&cpu, F_CS), 0x2000);
    assert_ne!(frame(&cpu, F_EFLAGS) & VM, 0, "pushed EFLAGS has VM");
    assert_eq!(frame(&cpu, F_ESP), 0xFFF0);
    assert_eq!(frame(&cpu, F_SS), 0x2800);
    assert_eq!(frame(&cpu, F_ES), 0x3800);
    assert_eq!(frame(&cpu, F_DS), 0x3000);
    assert_eq!(frame(&cpu, F_FS), 0x4000);
    assert_eq!(frame(&cpu, F_GS), 0x5000);
    assert_eq!(cpu.sp, ESP0 - 40);
    assert_eq!(cpu.ss, 0x10);
    assert_eq!(
        (cpu.ds, cpu.es, cpu.fs, cpu.gs),
        (0, 0, 0, 0),
        "data segments nulled"
    );
}

#[test]
fn iopl_sensitive_instructions_fault_below_iopl_3() {
    for code in [
        &[0xFA][..],   // cli
        &[0xFB],       // sti
        &[0x9C],       // pushf
        &[0x9D],       // popf
        &[0xCD, 0x30], // int 30h
        &[0xCF],       // iret
        &[0x66, 0x9C], // pushfd
    ] {
        let cpu = boot(Setup::default(), code);
        assert_in_handler(&cpu, H_HLT);
        assert_eq!(frame(&cpu, F_ERR), 0, "{code:02X?} -> #GP(0)");
        assert_eq!(frame(&cpu, F_EIP), 0, "{code:02X?} restarts");
    }
}

#[test]
fn int3_and_into_do_not_need_iopl_3() {
    // The gates of vectors 3 and 4 have DPL 0, which the error code of #GP tells
    for (code, vector, gate) in [
        (&[0xCC][..], 3, 0x8E),                     // int3
        (&[0xCC], 3, 0xEE),                         // int3
        (&[0xB0, 0x7F, 0x04, 0x01, 0xCE], 4, 0xEE), // mov al,7Fh / add al,1 / into
    ] {
        let mut cpu = start(Setup::default(), code);
        cpu.memory.data[(IDT + vector * 8 + 5) as usize] = gate;
        run(&mut cpu, 200);
        assert_in_handler(&cpu, H_HLT);
        if gate == 0x8E {
            assert_eq!(frame(&cpu, F_ERR), vector * 8 + 2);
            assert_eq!(frame(&cpu, F_EIP), 0);
        } else {
            assert_eq!(frame(&cpu, F_EIP), code.len() as u32, "behind it");
            assert_eq!(cpu.sp, ESP0 - 36, "no error code");
        }
    }
}

#[test]
fn iopl_3_allows_cli_and_pushf_without_exposing_vm() {
    let cpu = boot(
        Setup {
            eflags: VM | IOPL3 | IF | 0x2,
            ..Setup::default()
        },
        &[
            0x66, 0x9C, // pushfd
            0xFA, // cli
            0xF4, // hlt -> #GP
        ],
    );
    assert_in_handler(&cpu, H_HLT);
    assert_eq!(frame(&cpu, F_EIP), 3);
    assert_eq!(frame(&cpu, F_EFLAGS) & IF, 0, "CLI cleared IF");
    let pushed = cpu.memory.r32(0x2_8000 + 0xFFEC);
    assert_eq!(pushed & VM, 0, "PUSHFD image has VM clear");
    assert_eq!(pushed & IOPL3, IOPL3);
}

#[test]
fn int_n_at_iopl_3_goes_through_the_idt() {
    let cpu = boot(
        Setup {
            eflags: VM | IOPL3 | 0x2,
            ..Setup::default()
        },
        &[0xCD, 0x30], // int 30h
    );
    assert_in_handler(&cpu, H_INT);
    assert_eq!(frame(&cpu, F_EIP), 2, "return address after INT");
    assert_eq!(frame(&cpu, F_CS), 0x2000);
    assert_eq!(frame(&cpu, F_DS), 0x3000);
}

#[test]
fn io_permission_bitmap_controls_ports_in_v86() {
    // IOPL 3 does not bypass the bitmap in V86
    let cpu = boot(
        Setup {
            eflags: VM | IOPL3 | 0x2,
            allowed_ports: vec![0x80, 0x3F8],
            ..Setup::default()
        },
        &[
            0xE6, 0x80, // out 80h,al: allowed
            0xBA, 0xF8, 0x03, // mov dx,3F8h
            0xEE, // out dx,al: allowed
            0xE6, 0x81, // out 81h,al: denied -> #GP(0)
        ],
    );
    assert_in_handler(&cpu, H_HLT);
    assert_eq!(frame(&cpu, F_EIP), 6);
    assert_eq!(cpu.memory.io_writes, vec![0x80, 0x3F8]);

    // A word access needs both ports' bits clear
    let cpu = boot(
        Setup {
            allowed_ports: vec![0x80],
            ..Setup::default()
        },
        &[0xE7, 0x80], // out 80h,ax
    );
    assert_in_handler(&cpu, H_HLT);
    assert_eq!(frame(&cpu, F_EIP), 0);
    assert!(cpu.memory.io_writes.is_empty());

    // INS/OUTS check DX against the bitmap too
    let cpu = boot(
        Setup {
            allowed_ports: vec![0x60],
            ..Setup::default()
        },
        &[
            0xBA, 0x60, 0x00, // mov dx,60h
            0x6E, // outsb: allowed
            0x42, // inc dx
            0x6E, // outsb: denied
        ],
    );
    assert_in_handler(&cpu, H_HLT);
    assert_eq!(frame(&cpu, F_EIP), 5);
    assert_eq!(cpu.memory.io_writes, vec![0x60]);
}

#[test]
fn monitor_emulates_and_iretd_resumes_v86() {
    let mut cpu = boot(
        Setup {
            skip_gp: true,
            ..Setup::default()
        },
        &[
            0xFA, // cli -> #GP, skipped by the monitor
            0xFB, // sti -> #GP, skipped
            0xC6, 0x06, 0x10, 0x00, 0x77, // mov byte [10h],77h (DS restored)
            0xEB, 0xFE, // jmp $
        ],
    );
    run(&mut cpu, 200);
    assert_eq!(cpu.memory.r32(COUNT), 2, "two faults emulated");
    assert_eq!(cpu.memory.data[0x3_0010], 0x77);
    assert!(cpu.in_v86_mode());
    assert_eq!(cpu.cpl(), 3);
    assert_eq!((cpu.cs, cpu.ip), (0x2000, 7));
    assert_eq!(
        (cpu.ds, cpu.es, cpu.fs, cpu.gs),
        (0x3000, 0x3800, 0x4000, 0x5000)
    );
    assert_eq!((cpu.ss, cpu.sp & 0xFFFF), (0x2800, 0xFFF0));
}

#[test]
fn hardware_interrupt_leaves_v86() {
    let mut cpu = boot(
        Setup {
            eflags: VM | IF | 0x2,
            ..Setup::default()
        },
        &[0xEB, 0xFE], // jmp $
    );
    assert!(cpu.in_v86_mode());
    assert!(cpu.trigger_hardware_interrupt(0x20));
    run(&mut cpu, 10);
    assert_in_handler(&cpu, H_HLT);
    assert_eq!(frame(&cpu, F_EIP), 0);
    assert_eq!(frame(&cpu, F_CS), 0x2000);
    assert_ne!(frame(&cpu, F_EFLAGS) & VM, 0);
}

#[test]
fn protected_mode_only_instructions_are_undefined_in_v86() {
    for code in [
        &[0x0F, 0x02, 0xC0][..], // lar ax,ax
        &[0x0F, 0x03, 0xC0],     // lsl ax,ax
        &[0x0F, 0x00, 0xC0],     // sldt ax
        &[0x0F, 0x00, 0xE0],     // verr ax
        &[0x63, 0xC0],           // arpl ax,ax
    ] {
        let cpu = boot(Setup::default(), code);
        assert_in_handler(&cpu, H_UD);
        assert_eq!(frame(&cpu, F_EIP), 0, "{code:02X?}");
    }
}

#[test]
fn iret_at_iopl_3_stays_in_v86_and_keeps_iopl() {
    let mut code = vec![0xCF]; // iret
    code.resize(0x1101, 0x90);
    // Return target 2100:0100 = linear 21100h is inside the code image
    code[0x1100] = 0xF4; // hlt -> #GP
    let cpu = boot(
        Setup {
            eflags: VM | IOPL3 | 0x2,
            // IRET frame at 2800:FFF0: IP=0100h, CS=2100h, FLAGS=0002h
            v86_stack: vec![0x00, 0x01, 0x00, 0x21, 0x02, 0x00],
            ..Setup::default()
        },
        &code,
    );
    assert_in_handler(&cpu, H_HLT);
    assert_eq!(frame(&cpu, F_CS), 0x2100);
    assert_eq!(frame(&cpu, F_EIP), 0x100);
    let flags = frame(&cpu, F_EFLAGS);
    assert_ne!(flags & VM, 0, "still V86");
    assert_eq!(flags & IOPL3, IOPL3, "IOPL kept");
    assert_eq!(frame(&cpu, F_ESP), 0xFFF6);
}
