//! Picture, sound and keyboard of the whole computer

use crate::PcSystem;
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
