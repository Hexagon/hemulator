//! Sound and controls of the whole console. The picture is `smoke_graphics` in
//! `lib.rs`.

use crate::Sg1000System;
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::cpu_z80::MemoryZ80;
use emu_core::sound_check::assert_tone;
use emu_core::System;

/// Plays 440 Hz and keeps the port of controller 1 at $C000
#[rustfmt::skip]
const PROGRAM: [u8; 20] = [
    0xF3,             // DI
    0x3E, 0x8E, 0xD3, 0x7F, // period $0FE for channel 0
    0x3E, 0x0F, 0xD3, 0x7F,
    0x3E, 0x90, 0xD3, 0x7F, // full volume
    // loop:
    0xDB, 0xDC,       // IN A,($DC)
    0x32, 0x00, 0xC0, // LD ($C000),A
    0x18, 0xF9,       // JR loop
];

fn system() -> Sg1000System {
    let mut rom = vec![0; 0x8000];
    rom[..PROGRAM.len()].copy_from_slice(&PROGRAM);
    let mut system = Sg1000System::new();
    system.mount("Cartridge", &rom).unwrap();
    system
}

#[test]
fn smoke_sound() {
    let mut system = system();
    let mut samples = Vec::new();
    for _ in 0..30 {
        system.step_frame().unwrap();
        samples.extend(system.get_audio_samples(735));
    }
    // 3579545 / 32 / $FE, after the start
    assert_tone(&samples[10 * 735..], 1, 44_100, 440.4);
}

#[test]
fn smoke_controls() {
    let mut system = system();
    // Triggers in bits 0 and 1, directions from bit 4; the port has the directions first
    for (buttons, port) in [
        (0u8, 0u8),
        (1 << 4, 1 << 0),
        (1 << 7, 1 << 3),
        (1 << 0 | 1 << 5, 1 << 4 | 1 << 1),
    ] {
        system.set_controller(0, buttons);
        system.step_frame().unwrap();
        assert_eq!(system.cpu.memory.read(0xC000), !port);
    }
}

#[test]
fn stops_at_breakpoints() {
    // LD ($C000),A in the loop
    let stop = Sg1000System::breakpoint_manager_mut;
    check_breakpoint(system, stop, 0x000F, 5).unwrap();
    check_data_breakpoint(system, stop, Breakpoint::new_write(0xC000), 5).unwrap();
}
