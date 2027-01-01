//! Picture, sound and keyboard of the whole computer

use crate::{PcSystem, SoundCardType};
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::cpu_8086::CpuModel;
use emu_core::cpu_8086::Memory8086;
use emu_core::sound_check::assert_tone;
use emu_core::types::Frame;
use emu_core::System;

/// A machine that boots `program` from a floppy disk
fn boot(program: &[u8]) -> PcSystem {
    boot_on(PcSystem::new(), program)
}

fn boot_on(mut system: PcSystem, program: &[u8]) -> PcSystem {
    let mut floppy = vec![0; 1_474_560];
    floppy[..program.len()].copy_from_slice(program);
    floppy[510..512].copy_from_slice(&[0x55, 0xAA]);
    system.mount("FloppyA", &floppy).unwrap();
    system.set_boot_priority(crate::BootPriority::FloppyFirst);
    system.boot_delay_frames = 0;
    system
}

fn run(system: &mut PcSystem, frames: usize) -> Frame {
    for _ in 1..frames {
        system.step_frame().unwrap();
    }
    system.step_frame().unwrap()
}

#[test]
fn smoke_graphics() {
    let mut system = boot(&[
        0xB8, 0x03, 0x00, 0xCD, 0x10, // MOV AX,3; INT 10h: clear the text screen
        0xB8, 0x00, 0xB8, 0x8E, 0xC0, // MOV AX,B800h; MOV ES,AX
        0x26, 0xC7, 0x06, 0x00, 0x00, 0xDB, 0x0C, // MOV word ES:[0],0CDBh: red block
        0xEB, 0xFE, // JMP $
    ]);
    let frame = run(&mut system, 10);
    let width = frame.width as usize;
    assert_eq!(width, 640);
    // One character of 8 dots, and nothing next to it
    let line = &frame.pixels[2 * width..3 * width];
    assert!(line[..8].iter().all(|&p| p == 0xFFFF_5555), "{:X}", line[0]);
    assert!(line[8..].iter().all(|&p| p == 0xFF00_0000), "{:X}", line[8]);
}

/// Looks for a Hercules as programs do, sets up its graphics and draws four dots
#[rustfmt::skip]
const HERCULES_GRAPHICS: [u8; 91] = [
    // wait up to 65536 reads for bit 7 of 3BAh to be 0, and stop on an MDA
    0xBA, 0xBA, 0x03, 0x31, 0xC9, 0xEC, 0xA8, 0x80, 0x74, 0x04, 0xE2, 0xF9, 0xEB, 0xFE,
    // 3BFh = 3: graphics and all memory; 3B8h = 2: graphics, no picture
    0xB0, 0x03, 0xBA, 0xBF, 0x03, 0xEE, 0xB0, 0x02, 0xBA, 0xB8, 0x03, 0xEE,
    // DS:SI = the table, DX = 3B4h
    0x0E, 0x1F, 0xFC, 0xBE, 0x4D, 0x7C, 0xBA, 0xB4, 0x03,
    // registers 0-13 of the 6845 from the table
    0x31, 0xC0, 0xEE, 0x42, 0x50, 0xAC, 0xEE, 0x58, 0x4A, 0x40, 0x3C, 0x0E, 0x75, 0xF4,
    // clear 64 KB from B0000h
    0xB8, 0x00, 0xB0, 0x8E, 0xC0, 0x31, 0xFF, 0x31, 0xC0, 0xB9, 0x00, 0x80, 0xF3, 0xAB,
    // MOV byte B000:[90],F0h: the fifth line
    0x26, 0xC6, 0x06, 0x5A, 0x00, 0xF0,
    // 3B8h = 0Ah: picture on; to the JMP $
    0xBA, 0xB8, 0x03, 0xB0, 0x0A, 0xEE, 0xEB, 0xBF,
    // the table: 720x348
    0x35, 0x2D, 0x2E, 0x07, 0x5B, 0x02, 0x57, 0x57, 0x02, 0x03, 0x00, 0x00, 0x00, 0x00,
];

#[test]
fn graphics_of_the_hercules() {
    let lit = |frame: &Frame| -> Vec<(usize, usize)> {
        assert_eq!((frame.width, frame.height), (720, 350));
        let dots = frame.pixels.iter().enumerate();
        let lit = dots.filter(|(_, &color)| color != 0xFF00_0000);
        lit.map(|(i, _)| (i % 720, i / 720)).collect()
    };
    let mut system = boot(&HERCULES_GRAPHICS);
    system.set_machine_option("video_mode", "Hercules").unwrap();
    system.boot_delay_frames = 0;
    run(&mut system, 40);
    let frame = run(&mut system, 1);
    // The picture begins at the third line of the monitor
    assert_eq!(lit(&frame), [(0, 6), (1, 6), (2, 6), (3, 6)]);
    let green = frame.pixels[6 * 720];
    // The color of the monitor changes at once.
    system.set_machine_option("monitor_color", "Amber").unwrap();
    let frame = run(&mut system, 1);
    assert_eq!(lit(&frame).len(), 4);
    assert_ne!(frame.pixels[6 * 720], green);

    // The same program finds out that this is not one.
    let mut system = boot(&HERCULES_GRAPHICS);
    system.set_machine_option("video_mode", "MDA").unwrap();
    system.boot_delay_frames = 0;
    run(&mut system, 40);
    let bus = system.cpu.bus();
    assert_eq!(bus.read(0xB0000), b' ');
    assert_eq!(bus.mda.as_ref().unwrap().crtc(1), 80);
}

#[test]
fn smoke_sound() {
    let mut system = boot(&[
        0xB0, 0xB6, 0xE6, 0x43, // MOV AL,0B6h; OUT 43h,AL: square wave
        0xB0, 0x98, 0xE6, 0x42, // period 2712
        0xB0, 0x0A, 0xE6, 0x42, //
        0xE4, 0x61, 0x0C, 0x03, 0xE6, 0x61, // speaker on
        0xEB, 0xFE, // JMP $
    ]);
    let mut samples = Vec::new();
    for _ in 0..30 {
        run(&mut system, 1);
        samples.extend(system.get_audio_samples(735));
    }
    // 1193182 / 2712, after the start
    assert_tone(&samples[15 * 2 * 735..], 2, 44_100, 440.0);
}

/// Bytes to the data port of the MPU-401 in UART mode
#[test]
fn smoke_midi() {
    let mut system = boot(&[
        0x31, 0xC0, 0x8E, 0xD8, 0xFC, // XOR AX,AX; MOV DS,AX; CLD
        0xBA, 0x31, 0x03, 0xB0, 0x3F, 0xEE, // MOV DX,331h; MOV AL,3Fh; OUT DX,AL
        0x4A, // DEC DX
        0xBE, 0x1A, 0x7C, 0xB9, 0x05, 0x00, // MOV SI,7C1Ah; MOV CX,5
        0xAC, 0xEE, 0xE2, 0xFC, // LODSB; OUT DX,AL; LOOP to the LODSB
        0xEB, 0xFE, 0x90, 0x90, // JMP $
        0xC0, 79, // program change: ocarina
        0x90, 69, 127, // A of 440 Hz
    ]);
    system.set_sound_card(SoundCardType::SoundBlaster16);
    let mut samples = Vec::new();
    for _ in 0..40 {
        run(&mut system, 1);
        samples.extend(system.get_audio_samples(735));
    }
    assert_tone(&samples[25 * 2 * 735..], 2, 44_100, 440.0);
}

/// Doom and others wait for a timer of the FM chip by reading its status 100
/// times, also on fast processors
#[test]
fn programs_find_the_fm_chip() {
    for model in [
        CpuModel::Intel8086,
        CpuModel::Intel80386,
        CpuModel::Intel80486DX2,
        CpuModel::IntelPentiumMMX,
        CpuModel::IntelPentiumII,
        CpuModel::IntelPentiumIII,
        CpuModel::AmdK62,
    ] {
        let mut system = boot(&[
            0x31, 0xC0, 0x8E, 0xD8, // XOR AX,AX; MOV DS,AX
            0xBA, 0x88, 0x03, // MOV DX,388h
            0xB0, 0x02, 0xEE, 0x42, 0xB0, 0xFF, 0xEE, 0x4A, // timer 1: 80 us
            0xB0, 0x04, 0xEE, 0x42, 0xB0, 0x21, 0xEE, 0x4A, // start it
            0xB9, 0x64, 0x00, // MOV CX,100
            0xEC, 0xE2, 0xFD, // IN AL,DX; LOOP to the IN
            0xEC, 0xA2, 0x00, 0x06, // IN AL,DX; MOV [0600h],AL
            0xEB, 0xFE, // JMP $
        ]);
        system.set_cpu_model(model);
        system.set_sound_card(SoundCardType::SoundBlaster16);
        run(&mut system, 3);
        let status = system.cpu.bus().read(0x600);
        assert_eq!(status & 0xE0, 0xC0, "{model:?}");
    }
}

#[test]
fn smoke_controls() {
    let mut system = boot(&[
        0xFB, 0x31, 0xC0, 0x8E, 0xD8, // STI; XOR AX,AX; MOV DS,AX
        0xB4, 0x00, 0xCD, 0x16, // MOV AH,0; INT 16h: wait for a key
        0xA3, 0x00, 0x06, // MOV [0600h],AX
        0xEB, 0xF7, // JMP to the MOV
    ]);
    run(&mut system, 10);
    let read = |system: &PcSystem| [0x600, 0x601].map(|at| system.cpu.bus().read(at));
    assert_eq!(read(&system), [0, 0]);
    // Scan codes of A and Enter
    for (scan_code, letter) in [(0x1E, b'a'), (0x1C, b'\r')] {
        system.key_press(scan_code);
        system.key_release(scan_code);
        run(&mut system, 3);
        assert_eq!(read(&system), [letter, scan_code]);
    }
}

#[test]
fn stops_at_breakpoints() {
    let program = [
        0x31, 0xC0, 0x8E, 0xD8, // XOR AX,AX; MOV DS,AX
        0xFF, 0x06, 0x00, 0x06, // INC word [0600h]
        0xEB, 0xFA, // JMP to the INC
    ];
    // Both machines of a check start at midnight, however long it takes to make them.
    let boot = |program: &[u8]| {
        let mut system = boot(program);
        for (register, value) in [(0, 0), (2, 0), (4, 0), (6, 1), (7, 1), (8, 1), (9, 0)] {
            system.cpu.bus_mut().rtc.poke(register, value);
        }
        system
    };
    let stop = PcSystem::breakpoint_manager_mut;
    check_breakpoint(|| boot(&program), stop, 0x7C08, 5).unwrap();
    check_data_breakpoint(|| boot(&program), stop, Breakpoint::new_read(0x600), 5).unwrap();
    check_data_breakpoint(|| boot(&program), stop, Breakpoint::new_write(0x601), 5).unwrap();

    let mut system = boot(&program);
    system.add_breakpoint(0x7C08);
    for n in 1..5 {
        run(&mut system, 1);
        assert_eq!(system.check_breakpoint(), Some(0x7C08));
        assert_eq!(system.cpu.bus().read(0x600), n);
    }
    // The pause before the boot sector is not a stop
    system.reset();
    run(&mut system, 1);
    assert_eq!(system.check_breakpoint(), None);
}

/// A program that sleeps in the BIOS (INT 15h AH=86h) wakes on time, and
/// the timer interrupt is served while it waits
#[test]
fn bios_wait_takes_the_time_asked_for() {
    let mut system = boot(&[
        0xFB, 0x31, 0xC0, 0x8E, 0xD8, // STI; XOR AX,AX; MOV DS,AX
        0xB4, 0x86, 0x31, 0xC9, 0xBA, 0x50, 0xC3, // AH=86h, CX:DX = 50,000 us
        0xCD, 0x15, // INT 15h
        0xFF, 0x06, 0x00, 0x06, // INC word [0600h]
        0xEB, 0xF1, // JMP to the MOV AH
    ]);
    let word = |system: &PcSystem, at| {
        system.cpu.bus().read(at) as u32 | (system.cpu.bus().read(at + 1) as u32) << 8
    };
    run(&mut system, 2);
    let (waits, ticks) = (word(&system, 0x600), word(&system, 0x46C));
    run(&mut system, 60);
    // One second: 20 waits of 50 ms and 18.2 timer ticks
    let waits = word(&system, 0x600) - waits;
    let ticks = word(&system, 0x46C) - ticks;
    assert!((19..=20).contains(&waits), "{waits} waits");
    assert!((18..=19).contains(&ticks), "{ticks} ticks");
}

/// The Pause key stops the program until another key is pressed, which the program
/// does not get. SysReq calls INT 15h AH=85h.
#[test]
fn the_pause_key_holds_the_program() {
    let mut system = boot(&[
        0x31, 0xC0, 0x8E, 0xD8, // XOR AX,AX; MOV DS,AX
        0xC7, 0x06, 0x54, 0x00, 0x20, 0x7C, // MOV word [54h],7C20h: INT 15h
        0xC7, 0x06, 0x56, 0x00, 0x00, 0x00, // MOV word [56h],0
        0xFB, // STI
        0xFF, 0x06, 0x00, 0x06, // INC word [0600h]
        0xEB, 0xFA, // JMP to the INC
        0, 0, 0, 0, 0, 0, 0, 0, 0, // up to 7C20h
        0x80, 0xFC, 0x85, // CMP AH,85h
        0x75, 0x08, // JNE +8
        0x2E, 0xA2, 0x02, 0x06, // MOV CS:[0602h],AL
        0xF8, // CLC
        0xCA, 0x02, 0x00, // RETF 2
        0xF9, // STC
        0xCA, 0x02, 0x00, // RETF 2
    ]);
    let word = |system: &PcSystem, at: u32| {
        let bus = system.cpu.bus();
        u16::from_le_bytes([bus.read(at), bus.read(at + 1)])
    };
    run(&mut system, 10);
    system.key_press_sdl2(72); // Pause
    system.key_release_sdl2(72);
    run(&mut system, 5);
    let count = word(&system, 0x600);
    run(&mut system, 10);
    assert_eq!(word(&system, 0x600), count, "stands still");
    system.key_press_sdl2(4); // A
    system.key_release_sdl2(4);
    run(&mut system, 5);
    assert_ne!(word(&system, 0x600), count, "goes on");
    assert_eq!(word(&system, 0x41A), word(&system, 0x41C), "no key");
    // Alt+Print Screen
    system.cpu.bus_mut().write(0x602, 0xFF);
    system.key_press_sdl2(226);
    system.key_press_sdl2(70);
    run(&mut system, 5);
    assert_eq!(system.cpu.bus().read(0x602), 0);
    system.key_release_sdl2(70);
    system.key_release_sdl2(226);
    run(&mut system, 5);
    assert_eq!(system.cpu.bus().read(0x602), 1);
}

/// INT 1Ah AH=06h calls INT 4Ah at the time that was set, and INT 15h AH=83h sets
/// a bit of the program after the time is over
#[test]
fn the_clock_rings_and_ends_a_wait() {
    let computer = PcSystem::with_cpu_model(CpuModel::Intel80386);
    let mut system = boot_on(
        computer,
        &[
            0x31, 0xC0, 0x8E, 0xD8, 0x8E, 0xC0, // XOR AX,AX; MOV DS,AX; MOV ES,AX
            0xC7, 0x06, 0x28, 0x01, 0x40, 0x7C, // MOV word [128h],7C40h: INT 4Ah
            0xC7, 0x06, 0x2A, 0x01, 0x00, 0x00, // MOV word [12Ah],0
            0xB4, 0x06, 0xB9, 0x00, 0x12, 0xB6, 0x02, // MOV AH,6; MOV CX,1200h; MOV DH,2
            0xCD, 0x1A, // INT 1Ah: 12:00:02
            0xB4, 0x06, 0xCD, 0x1A, // MOV AH,6; INT 1Ah: there is one
            0x0F, 0x92, 0x06, 0x02, 0x06, // SETC [0602h]
            0xB8, 0x00, 0x83, 0xBB, 0x01, 0x06, // MOV AX,8300h; MOV BX,601h
            0xB9, 0x07, 0x00, 0xBA, 0x20, 0xA1, // MOV CX,7; MOV DX,A120h: 0.5 s
            0xCD, 0x15, // INT 15h
            0xFB, 0xEB, 0xFE, // STI; JMP $
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // up to 7C40h
            0x2E, 0xFE, 0x06, 0x00, 0x06, // INC byte CS:[0600h]
            0xCF, // IRET
        ],
    );
    let rtc = &mut system.cpu.bus_mut().rtc;
    for (register, value) in [(0, 0x00), (2, 0x00), (4, 0x12)] {
        rtc.poke(register, value);
    }
    let bytes = |system: &PcSystem| [0x600, 0x601, 0x602].map(|at| system.cpu.bus().read(at));
    run(&mut system, 24);
    assert_eq!(bytes(&system), [0, 0, 1], "after 0.4 seconds");
    run(&mut system, 12);
    assert_eq!(bytes(&system), [0, 0x80, 1], "after 0.6 seconds");
    assert_eq!(system.cpu.bus().read(0x4A0), 0);
    run(&mut system, 100);
    assert_eq!(bytes(&system), [1, 0x80, 1], "after 2.3 seconds");
}
