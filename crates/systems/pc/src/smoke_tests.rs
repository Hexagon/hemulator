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
    let mut floppy = vec![0; 1_474_560];
    floppy[..program.len()].copy_from_slice(program);
    floppy[510..512].copy_from_slice(&[0x55, 0xAA]);
    let mut system = PcSystem::new();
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
