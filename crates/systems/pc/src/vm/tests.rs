use crate::{BootPriority, CpuModel, MachineType, PcSystem, ProcessorMode};
use emu_core::System;
use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Windows has memory for one virtual machine in a program at a time, and the next one would
/// go on in the emulator. So the tests take turns.
struct Pc {
    pc: PcSystem,
    _turn: MutexGuard<'static, ()>,
}

impl Deref for Pc {
    type Target = PcSystem;

    fn deref(&self) -> &PcSystem {
        &self.pc
    }
}

impl DerefMut for Pc {
    fn deref_mut(&mut self) -> &mut PcSystem {
        &mut self.pc
    }
}

/// A PC that starts `program` from a floppy in protected mode, with flat segments. `None`
/// where the host has no virtual machines for us. The output says so then.
fn boot(program: &[u8], mode: ProcessorMode) -> Option<Pc> {
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    // cli; xor ax,ax; mov ds,ax; lgdt [7D80h]; mov eax,cr0; or al,1; mov cr0,eax;
    // jmp 8:7C20h
    let mut code = vec![
        0xFA, 0x31, 0xC0, 0x8E, 0xD8, 0x0F, 0x01, 0x16, 0x80, 0x7D, 0x0F, 0x20, 0xC0, 0x0C, 0x01,
        0x0F, 0x22, 0xC0, 0xEA, 0x20, 0x7C, 0x08, 0x00,
    ];
    code.resize(0x20, 0x90);
    // mov ax,10h; mov ds,ax; mov es,ax; mov ss,ax; mov esp,7000h
    code.extend([0x66, 0xB8, 0x10, 0, 0x8E, 0xD8, 0x8E, 0xC0, 0x8E, 0xD0]);
    code.extend([0xBC, 0, 0x70, 0, 0]);
    // in al,92h; or al,2; out 92h,al. Without A20 the emulator would do everything.
    code.extend([0xE4, 0x92, 0x0C, 2, 0xE6, 0x92]);
    code.extend(program);
    assert!(code.len() < 0x180);
    code.resize(0x180, 0);
    code.extend([0x17, 0, 0x88, 0x7D, 0, 0, 0, 0]);
    code.extend([0; 8]);
    code.extend([0xFF, 0xFF, 0, 0, 0, 0x9B, 0xCF, 0]);
    code.extend([0xFF, 0xFF, 0, 0, 0, 0x93, 0xCF, 0]);
    code.resize(1_474_560, 0);
    code[510..512].copy_from_slice(&[0x55, 0xAA]);

    let mut pc = PcSystem::new();
    for (id, value) in [
        ("machine_type", MachineType::Unrestricted.value()),
        ("cpu_model", CpuModel::IntelPentiumIII.value()),
        ("memory_kb", "16384".into()),
    ] {
        pc.set_machine_option(id, &value).unwrap();
    }
    pc.mount("FloppyA", &code).unwrap();
    pc.set_boot_priority(BootPriority::FloppyFirst);
    pc.boot_delay_frames = 0;
    if let Err(why) = pc.set_processor_mode(mode) {
        println!("not tested: {why}");
        return None;
    }
    Some(Pc { pc, _turn })
}

fn word(pc: &PcSystem, address: u32) -> u32 {
    (0..4)
        .rev()
        .fold(0, |v, i| v << 8 | pc.cpu.mem_read(address + i) as u32)
}

/// Run until the program writes 1 to 600h.
fn run(pc: &mut PcSystem) {
    for _ in 0..200 {
        pc.step_frame().unwrap();
        if word(pc, 0x600) == 1 {
            return;
        }
    }
    panic!("the program did not end: {:?}", pc.cpu.get_registers());
}

/// mov dword [600h],1; jmp $
const END: [u8; 12] = [0xC7, 0x05, 0, 6, 0, 0, 1, 0, 0, 0, 0xEB, 0xFE];

fn both(program: &[u8], results: &[u32]) -> Option<Vec<u32>> {
    let program = [program, &END].concat();
    let result = |mode| {
        let mut pc = boot(&program, mode)?;
        run(&mut pc);
        assert_eq!(pc.processor_mode(), mode);
        Some(results.iter().map(|at| word(&pc, *at)).collect::<Vec<_>>())
    };
    let virtual_result = result(ProcessorMode::Virtual)?;
    assert_eq!(
        Some(&virtual_result),
        result(ProcessorMode::Emulated).as_ref()
    );
    Some(virtual_result)
}

use emu_core::options::OptionValue;

/// Else the tests here would only try the emulator.
#[test]
fn uses_the_processor_of_the_host() {
    if let Some(mut pc) = boot(&END, ProcessorMode::Virtual) {
        run(&mut pc);
        assert!(pc.cpu.can_leave());
    }
}

/// While other programs have the processor of the host, no time goes by for the PC. Windows
/// 98 stood still otherwise.
#[test]
fn time_of_other_programs_does_not_count() {
    let mut time = super::ThreadTime {
        at: 1000,
        unseen: 0,
    };
    assert_eq!(time.part(500, 1500, 490, 50), 500);
    // Away for most of it
    assert_eq!(time.part(5000, 1900, 20, 50), 70);
    // Old Windows does not know how long the program ran.
    assert_eq!(time.part(5000, 1930, 0, 50), 30);
    // Short runs before were counted already.
    time.unseen = 100;
    assert_eq!(time.part(5000, 2080, 0, 50), 50);
}

#[test]
fn calculates_the_same() {
    // mov ecx,1000000; l: add eax,ecx; imul edx,eax,7; xor eax,edx; loop l;
    // mov [604h],eax; pushfd; pop [608h]
    let program = [
        0xB9, 0x40, 0x42, 0x0F, 0, 0x01, 0xC8, 0x6B, 0xD0, 7, 0x31, 0xD0, 0xE2, 0xF7, 0xA3, 4, 6,
        0, 0, 0x9C, 0x8F, 0x05, 8, 6, 0, 0,
    ];
    both(&program, &[0x604, 0x608]);
}

/// The registers of the FPU and SSE go back and forth between the two.
#[test]
fn keeps_the_floating_point_registers() {
    // finit; fldpi; fld1; mov eax,3F800000h; movd mm.. is left out; push eax;
    // movss xmm3,[esp]; then an access to display memory, so that the emulator goes on;
    // fadd st0,st1; fstp dword [604h]; fstp dword [608h]; fnstsw ax; mov [60Ch],eax;
    // addss xmm3,xmm3; movss [610h],xmm3
    let program = [
        0x0F, 0x20, 0xE0, 0x66, 0x0D, 0, 6, 0x0F, 0x22, 0xE0, // CR4: SSE
        0xDB, 0xE3, 0xD9, 0xEB, 0xD9, 0xE8, 0xB8, 0, 0, 0x80, 0x3F, 0x50, //
        0xF3, 0x0F, 0x10, 0x1C, 0x24, 0xA3, 0, 0, 0x0A, 0, //
        0xD8, 0xC1, 0xD9, 0x1D, 4, 6, 0, 0, 0xD9, 0x1D, 8, 6, 0, 0, 0xDF, 0xE0, 0xA3, 0x0C, 6, 0,
        0, 0xF3, 0x0F, 0x58, 0xDB, 0xF3, 0x0F, 0x11, 0x1D, 0x10, 6, 0, 0,
    ];
    let Some(results) = both(&program, &[0x604, 0x608, 0x60C, 0x610]) else {
        return;
    };
    let floats = [results[0], results[1], results[3]].map(f32::from_bits);
    let pi = std::f64::consts::PI;
    assert_eq!(floats, [(pi + 1.0) as f32, pi as f32, 2.0]);
}

/// Ports, CPUID, a register of the processor, and memory above 1 MB
#[test]
fn asks_the_machine() {
    // CMOS 15h; cpuid 1; rdmsr 1Bh is left out; write and read at 2 MB
    let program = [
        0xB0, 0x15, 0xE6, 0x70, 0x31, 0xC0, 0xE4, 0x71, 0xA3, 4, 6, 0, 0, // in al,71h
        0xB8, 1, 0, 0, 0, 0x0F, 0xA2, 0xA3, 8, 6, 0, 0, 0x89, 0x15, 0x0C, 6, 0, 0, // cpuid
        0xB8, 0x78, 0x56, 0x34, 0x12, 0xA3, 0, 0, 0x20, 0, 0xA1, 0, 0, 0x20, 0, 0xA3, 0x10, 6, 0,
        0,
    ];
    if let Some(results) = both(&program, &[0x604, 0x608, 0x60C, 0x610]) {
        assert_eq!((results[0], results[3]), (0x80, 0x1234_5678));
    }
}

/// The BIOS has turned the memory types on, and those that a program changes stay when the
/// emulator goes on for a while. Windows 98 stopped with a driver for the Voodoo3 on a
/// Pentium II when they were off.
#[test]
fn has_memory_types() {
    // mov ecx,2FFh; rdmsr; mov [604h],eax; mov ecx,201h; rdmsr; mov [608h],eax;
    // mov [60Ch],edx; mov ecx,202h; mov eax,0E8000001h; xor edx,edx; wrmsr;
    // mov [0A0000h],eax; xor eax,eax; rdmsr; mov [610h],eax
    let program = [
        0xB9, 0xFF, 2, 0, 0, 0x0F, 0x32, 0xA3, 4, 6, 0, 0, 0xB9, 1, 2, 0, 0, 0x0F, 0x32, 0xA3, 8,
        6, 0, 0, 0x89, 0x15, 0x0C, 6, 0, 0, 0xB9, 2, 2, 0, 0, 0xB8, 1, 0, 0, 0xE8, 0x31, 0xD2,
        0x0F, 0x30, 0xA3, 0, 0, 0x0A, 0, 0x31, 0xC0, 0x0F, 0x32, 0xA3, 0x10, 6, 0, 0,
    ];
    if let Some(results) = both(&program, &[0x604, 0x608, 0x60C, 0x610]) {
        assert_eq!(results, [0xC00, 0xFF00_0800, 0xF, 0xE800_0001]);
    }
    let program = [&program[..], &END].concat();
    let Some(mut pc) = boot(&program, ProcessorMode::Virtual) else {
        return;
    };
    run(&mut pc);
    assert_eq!(pc.cpu.cpu.memory_types().unwrap()[3], 0xE800_0001);
}

/// A program goes back to real mode with the interrupt table that it had at the start, and
/// calls an interrupt there. The PC restarted in Setup of Windows 98.
#[test]
fn calls_interrupts_in_real_mode() {
    let program = [
        // sidt [604h]; mov dword [180h],7C82h; lgdt [7C89h]; lidt [604h]; jmp 8:7C5Bh
        0x0F, 0x01, 0x0D, 4, 6, 0, 0, 0xC7, 0x05, 0x80, 1, 0, 0, 0x82, 0x7C, 0, 0, 0x0F, 0x01, 0x15,
        0x89, 0x7C, 0, 0, 0x0F, 0x01, 0x1D, 4, 6, 0, 0, 0xEA, 0x5B, 0x7C, 0, 0, 8, 0,
        // 7C5B, 16 bits: mov ax,10h; mov ds,ax; mov ss,ax; mov eax,cr0; and al,0FEh;
        // mov cr0,eax; jmp 0:7C6Fh
        0xB8, 0x10, 0, 0x8E, 0xD8, 0x8E, 0xD0, 0x0F, 0x20, 0xC0, 0x24, 0xFE, 0x0F, 0x22, 0xC0, 0xEA,
        0x6F, 0x7C, 0, 0,
        // 7C6F, real mode: xor ax,ax; mov ds,ax; mov ss,ax; mov sp,7000h; int 60h;
        // mov word [600h],1; jmp $
        0x31, 0xC0, 0x8E, 0xD8, 0x8E, 0xD0, 0xBC, 0, 0x70, 0xCD, 0x60, 0xC7, 6, 0, 6, 1, 0, 0xEB,
        0xFE, // 7C82, the interrupt: mov word [610h],1234h; iret
        0xC7, 6, 0x10, 6, 0x34, 0x12, 0xCF, // 7C89, the segments
        0x17, 0, 0x8F, 0x7C, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0, 0, 0, 0x9B, 0, 0, 0xFF,
        0xFF, 0, 0, 0, 0x93, 0, 0,
    ];
    for mode in [ProcessorMode::Virtual, ProcessorMode::Emulated] {
        let Some(mut pc) = boot(&program, mode) else {
            return;
        };
        run(&mut pc);
        assert_eq!(word(&pc, 0x604), 0x3FF, "{mode:?}");
        assert_eq!(word(&pc, 0x610), 0x1234, "{mode:?}");
    }
}

/// The user changes between the two while a program counts.
#[test]
fn changes_while_it_runs() {
    // l: inc dword [604h]; mov eax,[604h]; mov [608h],eax; jmp l
    let program = [
        0xFF, 0x05, 4, 6, 0, 0, 0xA1, 4, 6, 0, 0, 0xA3, 8, 6, 0, 0, 0xEB, 0xEE,
    ];
    let Some(mut pc) = boot(&program, ProcessorMode::Virtual) else {
        return;
    };
    // Other parts make it another PC, which keeps the choice.
    pc.set_machine_option("sound_card", "SoundBlaster16")
        .unwrap();
    pc.boot_delay_frames = 0;
    assert_eq!(pc.processor_mode(), ProcessorMode::Virtual);
    let mut last = 0;
    for mode in [
        ProcessorMode::Virtual,
        ProcessorMode::Emulated,
        ProcessorMode::Virtual,
        ProcessorMode::Emulated,
    ] {
        pc.set_machine_option("processor_mode", &mode.value())
            .unwrap();
        for _ in 0..3 {
            pc.step_frame().unwrap();
        }
        let count = word(&pc, 0x604);
        assert!(count > last + 1000, "{mode:?}: {last} to {count}");
        assert!(count - word(&pc, 0x608) <= 1);
        last = count;
        // A save state from the one goes on in the other.
        let state = pc.save_state();
        pc.load_state(&state).unwrap();
        assert_eq!(word(&pc, 0x604), count);
    }
}

/// The timer interrupt wakes a program that waits with HLT.
#[test]
fn takes_interrupts() {
    // A table at 1000h with an interrupt gate for vector 8 to the handler at 7CF0h:
    // mov dword [1040h],00087CF0h; mov dword [1044h],00008E00h; lidt [7CE8h];
    // sti; l: hlt; cmp dword [604h],10; jb l; cli
    let mut program = vec![
        0xC7, 0x05, 0x40, 0x10, 0, 0, 0xF0, 0x7C, 8, 0, 0xC7, 0x05, 0x44, 0x10, 0, 0, 0, 0x8E, 0,
        0, 0x0F, 0x01, 0x1D, 0xE8, 0x7C, 0, 0, 0xFB, 0xF4, 0x83, 0x3D, 4, 6, 0, 0, 10, 0x72, 0xF6,
        0xFA,
    ];
    program.extend(END);
    program.resize(0xE8 - 0x35, 0);
    program.extend([0xFF, 7, 0, 0x10, 0, 0, 0, 0]);
    // push eax; inc dword [604h]; mov al,20h; out 20h,al; pop eax; iretd
    program.extend([
        0x50, 0xFF, 0x05, 4, 6, 0, 0, 0xB0, 0x20, 0xE6, 0x20, 0x58, 0xCF,
    ]);
    for mode in [ProcessorMode::Emulated, ProcessorMode::Virtual] {
        let Some(mut pc) = boot(&program, mode) else {
            return;
        };
        run(&mut pc);
        assert_eq!(word(&pc, 0x604), 10, "{mode:?}");
    }
}

/// A driver writes to the memory of its card for so long that interrupts come meanwhile. The
/// emulator goes on with it after each, and the processor of the host takes over after that.
#[test]
fn goes_on_with_the_memory_of_a_card_after_interrupts() {
    // A table and a handler as in the test before, and then:
    let mut program = vec![
        0xC7, 0x05, 0x40, 0x10, 0, 0, 0xF0, 0x7C, 8, 0, 0xC7, 0x05, 0x44, 0x10, 0, 0, 0, 0x8E, 0,
        0, 0x0F, 0x01, 0x1D, 0xE8, 0x7C, 0, 0, 0xFB, // ... sti
        0xBF, 0, 0, 0, 0xE8, 0x31, 0xDB, // a: mov edi,E8000000h; xor ebx,ebx
        0xB9, 0, 0x10, 0, 0, // mov ecx,1000h
        0x88, 0x0F, 0xBA, 50, 0, 0, 0, 0x4A, 0x75,
        0xFD, // b: mov [edi],cl; mov edx,50; c: dec edx; jnz c
        0x0F, 0xB6, 0x07, 0x01, 0xC3, // movzx eax,byte [edi]; add ebx,eax
        0x47, 0x49, 0x75, 0xED, // inc edi; dec ecx; jnz b
        0x83, 0x3D, 4, 6, 0, 0, 3, 0x72, 0xD8, // cmp dword [604h],3; jb a
        0xFA, 0x89, 0x1D, 8, 6, 0, 0, // cli; mov [608h],ebx
        0xB9, 0x40, 0x42, 0x0F, 0, 0x49, 0x75, 0xFD, // mov ecx,1000000; d: dec ecx; jnz d
    ];
    program.extend(END);
    program.resize(0xE8 - 0x35, 0);
    program.extend([0xFF, 7, 0, 0x10, 0, 0, 0, 0]);
    program.extend([
        0x50, 0xFF, 0x05, 4, 6, 0, 0, 0xB0, 0x20, 0xE6, 0x20, 0x58, 0xCF,
    ]);
    for mode in [ProcessorMode::Emulated, ProcessorMode::Virtual] {
        let Some(mut pc) = boot(&program, mode) else {
            return;
        };
        for (id, value) in [
            ("machine_type", MachineType::Pentium440Fx.value()),
            ("cpu_model", CpuModel::IntelPentiumII.value()),
            ("video_mode", "GeForce 3".into()),
        ] {
            pc.set_machine_option(id, &value).unwrap();
        }
        pc.boot_delay_frames = 0;
        run(&mut pc);
        assert_eq!(pc.processor_mode(), mode);
        assert_eq!(word(&pc, 0x604), 3, "{mode:?}");
        // 16 times 0 to 255
        assert_eq!(word(&pc, 0x608), 16 * 255 * 128, "{mode:?}");
    }
}

/// The timer fires several times while the processor of the host works without a stop.
/// More often than this, a busy Windows computer cannot keep up: at 4661 Hz GitHub's lost 5 %.
/// Without the parts of `host_clock.rs`, half of the interrupts are lost here.
#[test]
fn loses_no_timer_interrupt() {
    // The same table and handler as above; the timer at 1554 Hz:
    // mov al,34h; out 43h,al; mov al,0; out 40h,al; mov al,3; out 40h,al; sti; jmp $
    let mut program = vec![
        0xC7, 0x05, 0x40, 0x10, 0, 0, 0xF0, 0x7C, 8, 0, 0xC7, 0x05, 0x44, 0x10, 0, 0, 0, 0x8E, 0,
        0, 0x0F, 0x01, 0x1D, 0xE8, 0x7C, 0, 0, 0xB0, 0x34, 0xE6, 0x43, 0xB0, 0, 0xE6, 0x40, 0xB0,
        3, 0xE6, 0x40, 0xFB, 0xEB, 0xFE,
    ];
    program.resize(0xE8 - 0x35, 0);
    program.extend([0xFF, 7, 0, 0x10, 0, 0, 0, 0]);
    // push eax; inc dword [604h]; mov al,20h; out 20h,al; pop eax; iretd
    program.extend([
        0x50, 0xFF, 0x05, 4, 6, 0, 0, 0xB0, 0x20, 0xE6, 0x20, 0x58, 0xCF,
    ]);
    for mode in [ProcessorMode::Emulated, ProcessorMode::Virtual] {
        let Some(mut pc) = boot(&program, mode) else {
            return;
        };
        while word(&pc, 0x604) == 0 {
            pc.step_frame().unwrap();
        }
        let (count, time) = (word(&pc, 0x604), pc.cpu.bus().elapsed_ns());
        for _ in 0..60 {
            pc.step_frame().unwrap();
        }
        let count = (word(&pc, 0x604) - count) as f64;
        let time = (pc.cpu.bus().elapsed_ns() - time) as f64;
        let expected = time * 1_193_182.0 / 768.0 / 1e9;
        assert!(
            (count / expected - 1.0).abs() < 0.02,
            "{mode:?}: {count} of {expected}"
        );
    }
}

/// The program changes where a page is, and the emulator executes the INVLPG for it. The
/// processor of the host must not use the old place then.
#[test]
fn forgets_old_pages() {
    let mut program = vec![
        // The page table at 3000h: each address is itself
        0xBF, 0, 0x30, 0, 0, 0xB8, 3, 0, 0, 0, 0xB9, 0, 4, 0, 0, 0xFC, //
        0xAB, 0x05, 0, 0x10, 0, 0, 0xE2, 0xF8, // l: stosd; add eax,1000h; loop l
        0xC7, 0x05, 0, 0x20, 0, 0, 3, 0x30, 0, 0, // the page directory at 2000h
        0xC7, 0x05, 0, 0, 3, 0, 0x11, 0, 0, 0, // mov dword [30000h],11h
        0xC7, 0x05, 0, 0x10, 3, 0, 0x22, 0, 0, 0, // mov dword [31000h],22h
        0xC7, 0x05, 0x40, 0x31, 0, 0, 3, 1, 3, 0, // 50000h is 30000h, a global page
        0xB8, 0, 0x20, 0, 0, 0x0F, 0x22, 0xD8, // CR3
        0x0F, 0x20, 0xE0, 0x0C, 0x80, 0x0F, 0x22, 0xE0, // CR4: global pages
        0x0F, 0x20, 0xC0, 0x0D, 0, 0, 0, 0x80, 0x0F, 0x22, 0xC0, // CR0: paging
        0xB9, 20, 0, 0, 0, // mov ecx,20
        0xA1, 0, 0, 5, 0, // m: mov eax,[50000h]
        0x01, 0x05, 4, 6, 0, 0, // add [604h],eax
        0x81, 0x35, 0x40, 0x31, 0, 0, 0, 0x10, 0, 0, // xor dword [3140h],1000h
        0xA2, 0, 0, 0x0A, 0, // mov [A0000h],al: here the emulator takes over
        0x0F, 0x01, 0x3D, 0, 0, 5, 0, // invlpg [50000h]
    ];
    program.extend([0x90; 40]);
    program.extend([0xE2, 0xB5]); // loop m
    if let Some(results) = both(&program, &[0x604]) {
        assert_eq!(results, [10 * 0x33]);
    }
}

/// A driver waits with the timer of its card. The time that the program sees there must not
/// stand still until the next picture, or it waits for seconds: with the GeForce 3, Windows
/// XP stayed black.
#[test]
fn timers_in_the_memory_of_a_card_go_on() {
    let program = [
        0xBE, 0, 0x94, 0, 0xE4, 0x8B, 0x3E, // mov esi,E4009400h; mov edi,[esi]
        0xB9, 100, 0, 0, 0, // mov ecx,100
        0x8B, 0x1E, // a: mov ebx,[esi]
        0x8B, 0x06, 0x29, 0xD8, 0x3D, 0x10, 0x27, 0, 0, // b: mov eax,[esi]; sub eax,ebx;
        0x72, 0xF5, 0x49, 0x75, 0xF0, // cmp eax,10000; jb b; dec ecx; jnz a
        0x8B, 0x06, 0x29, 0xF8, 0xA3, 4, 6, 0,
        0, // mov eax,[esi]; sub eax,edi; mov [604h],eax
    ];
    let program = [&program[..], &END].concat();
    for mode in [ProcessorMode::Emulated, ProcessorMode::Virtual] {
        let Some(mut pc) = boot(&program, mode) else {
            return;
        };
        for (id, value) in [
            ("machine_type", MachineType::Pentium440Fx.value()),
            ("cpu_model", CpuModel::IntelPentiumII.value()),
            ("video_mode", "GeForce 3".into()),
        ] {
            pc.set_machine_option(id, &value).unwrap();
        }
        pc.boot_delay_frames = 0;
        run(&mut pc);
        assert_eq!(pc.processor_mode(), mode);
        // 100 times 10 us. Each can take a few ms more when other programs keep the host
        // busy, but 100 pictures are 1.7 seconds.
        let ns = word(&pc, 0x604);
        assert!(
            (1_000_000..1_000_000_000).contains(&ns),
            "{mode:?}: {ns} ns"
        );
    }
}

/// Windows XP reads the status of the MIDI port 65,536 times when it waits for an answer.
/// Each read took the virtual CPU 12 to 25 us, and that was 10 s of its start. The bus needs
/// 1 us, and drivers count on that.
#[test]
fn many_reads_of_a_sound_port_take_the_time_of_the_bus() {
    const READS: u32 = 30_000;
    let mut program = vec![0x66, 0xBA, 0x31, 3, 0xB9]; // mov dx,331h; mov ecx,READS
    program.extend(READS.to_le_bytes());
    program.extend([0xEC, 0xE2, 0xFD, 0xA2, 4, 6, 0, 0]); // l: in al,dx; loop l; mov [604h],al
    program.extend(END);
    for mode in [ProcessorMode::Emulated, ProcessorMode::Virtual] {
        let Some(mut pc) = boot(&program, mode) else {
            return;
        };
        pc.set_machine_option("sound_card", "SoundBlaster16")
            .unwrap();
        pc.boot_delay_frames = 0;
        let start = std::time::Instant::now();
        run(&mut pc);
        let time = start.elapsed();
        println!("{mode:?}: {time:?} with the start of the PC");
        assert_eq!(pc.processor_mode(), mode);
        // Nothing to read, and ready for a command
        assert_eq!(word(&pc, 0x604), 0xBF);
        if mode == ProcessorMode::Virtual {
            assert!(time.as_micros() >= READS as u128, "{time:?}");
        }
    }
}

#[test]
fn only_the_same_answer_again_and_again_is_a_wait() {
    let mut waiting = super::Waiting::default();
    for _ in 0..3 {
        for _ in 1..super::READS_BEFORE_WAITING {
            assert!(!waiting.read(0x331, 0x80));
        }
        assert!(!waiting.read(0x331, 0x00));
    }
    for _ in 1..super::READS_BEFORE_WAITING {
        assert!(!waiting.read(0x22C, 0x00));
    }
    assert!(waiting.read(0x22C, 0x00));
}

#[test]
fn a_second_pc_says_that_the_virtual_cpu_is_taken() {
    // jmp $
    let Some(first) = boot(&[0xEB, 0xFE], ProcessorMode::Virtual) else {
        return;
    };
    let mut second = PcSystem::new();
    match second.set_processor_mode(ProcessorMode::Virtual) {
        Ok(()) => println!("this computer has more than one"),
        Err(why) => assert!(why.starts_with("Another PC"), "{why}"),
    }
    let Pc { pc, _turn } = first;
    drop(pc);
    second.set_processor_mode(ProcessorMode::Virtual).unwrap();
    assert_eq!(second.processor_mode(), ProcessorMode::Virtual);
}

/// 16-bit Windows goes back and forth between protected and real mode, and the processor of
/// the host does both. In real mode the program calls the BIOS, uses a port and the memory of
/// a device, and takes interrupts.
#[test]
fn real_mode_in_the_virtual_machine() {
    let program = [
        0xFC, // cld
        0x0F, 0x01, 0x15, 0xAA, 0x7C, 0x00, 0x00, // lgdt [gdtr]
        0xC7, 0x05, 0x0C, 0x06, 0x00, 0x00, 0xF4, 0x01, 0x00, 0x00, // mov dword [60Ch],500
        0xEA, 0x4E, 0x7C, 0x00, 0x00, 0x18, 0x00, // l: jmp 18h:pm16
        0xB8, 0x20, 0x00, // pm16: mov ax,20h
        0x8E, 0xD8, // mov ds,ax
        0x8E, 0xC0, // mov es,ax
        0x8E, 0xD0, // mov ss,ax
        0x0F, 0x20, 0xC0, // mov eax,cr0
        0x24, 0xFE, // and al,0FEh
        0x0F, 0x22, 0xC0, // mov cr0,eax
        0xEA, 0x64, 0x7C, 0x00, 0x00, // jmp 0:rm
        0x31, 0xC0, // rm: xor ax,ax
        0x8E, 0xD8, // mov ds,ax
        0x8E, 0xD0, // mov ss,ax
        0xB0, 0x60, // mov al,60h
        0x8E, 0xC0, // mov es,ax
        0x26, 0xFF, 0x06, 0x20, 0x00, // inc word [es:20h]
        0xCD, 0x12, // int 12h
        0xA3, 0x08, 0x06, // mov [608h],ax
        0xE4, 0x61, // in al,61h
        0xB8, 0x00, 0xA0, // mov ax,0A000h
        0x8E, 0xC0, // mov es,ax
        0x26, 0xA2, 0x00, 0x00, // mov [es:0],al
        0xFB, // sti
        0x90, // nop
        0xFA, // cli
        0x0F, 0x20, 0xC0, // mov eax,cr0
        0x0C, 0x01, // or al,1
        0x0F, 0x22, 0xC0, // mov cr0,eax
        0x66, 0xEA, 0x96, 0x7C, 0x00, 0x00, 0x08, 0x00, // jmp dword 8:back
        0x66, 0xB8, 0x10, 0x00, // back: mov ax,10h
        0x8E, 0xD8, // mov ds,ax
        0x8E, 0xC0, // mov es,ax
        0x8E, 0xD0, // mov ss,ax
        0xFF, 0x0D, 0x0C, 0x06, 0x00, 0x00, // dec dword [60Ch]
        0x75, 0x9F, // jnz l
        0xEB, 0x2E, // jmp done
        0x27, 0x00, // gdtr: dw 27h
        0xB0, 0x7C, 0x00, 0x00, // dd gdt
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
        0xFF, 0xFF, 0x00, 0x00, 0x00, 0x9B, 0xCF, 0x00, //
        0xFF, 0xFF, 0x00, 0x00, 0x00, 0x93, 0xCF, 0x00, //
        0xFF, 0xFF, 0x00, 0x00, 0x00, 0x9B, 0x00, 0x00, //
        0xFF, 0xFF, 0x00, 0x00, 0x00, 0x93, 0x00, 0x00, //
    ];
    if let Some(results) = both(&program, &[0x620, 0x608]) {
        assert_eq!(results[0] & 0xFFFF, 500);
    }
}
